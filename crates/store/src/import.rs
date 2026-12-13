//! 从旧版本升级：把配置文件里的渠道、价格、令牌，以及 JSON Lines 格式的用量日志导入数据库。
//! 各导一次，导完在 settings 表里做个标记，之后不再读取。

use std::io::{BufRead, BufReader};
use std::path::Path;

use billing::{Outcome, UsageRecord};
use router::ChannelConfig;
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;

use crate::config::GatewayConfig;
use crate::crypto::SecretKey;
use crate::db::now_rfc3339;
use crate::error::{Result, StoreError};
use crate::settings::{self, LEGACY_CONFIG_IMPORTED, LEGACY_USAGE_IMPORTED};
use crate::users::{self, NewUser, Role};
use crate::{channels, prices, tokens, usage};

/// 旧令牌不知道明文，页面上显示这个。
const LEGACY_KEY_HINT: &str = "旧令牌";

#[derive(Debug, Default, PartialEq)]
pub struct ConfigImport {
    pub channels: usize,
    pub prices: usize,
    /// 按令牌的 owner 新建的账号（没有密码，不能登录网页）
    pub users: usize,
    pub tokens: usize,
    /// 数据库里已经有了、没有导入的东西
    pub skipped: Vec<String>,
}

#[derive(Debug, Default, PartialEq)]
pub struct UsageImport {
    pub records: usize,
    /// 解析不了的行，比如进程被强制杀掉时最后一行只写了一半
    pub skipped_lines: usize,
}

/// 导入配置文件里的渠道、价格和令牌，已经导入过就返回 None。全部成功才提交。
///
/// 渠道的 key 可以写成 "env:变量名"，从 `env` 里取值；启用的渠道缺环境变量会报错，和旧版本启动时一样。
/// 令牌按 owner 归到账号下：没有这个用户名的账号就新建一个（没有密码，不能登录网页，管理员可以给它设密码）。
pub fn legacy_config(
    conn: &mut Connection,
    secret: &SecretKey,
    config: &GatewayConfig,
    env: impl Fn(&str) -> Option<String>,
) -> Result<Option<ConfigImport>> {
    if settings::get(conn, LEGACY_CONFIG_IMPORTED)?.is_some() {
        return Ok(None);
    }
    let tx = conn.transaction()?;
    let mut report = ConfigImport::default();

    for channel in &config.channels {
        if channels::exists(&tx, &channel.name)? {
            report.skipped.push(format!("渠道 {}（已经有同名的渠道）", channel.name));
            continue;
        }
        let mut channel = channel.clone();
        channel.keys = resolve_keys(&channel, &env)?;
        channels::insert(&tx, secret, &channel)
            .map_err(|e| StoreError::invalid(format!("导入渠道 {} 失败：{e}", channel.name)))?;
        report.channels += 1;
    }

    for (model, price) in &config.models {
        if tx.query_row("SELECT 1 FROM prices WHERE model = ?1", [model], |_| Ok(())).optional()?.is_some() {
            report.skipped.push(format!("模型 {model} 的价格（数据库里已经有了）"));
            continue;
        }
        prices::set(&tx, model, *price)
            .map_err(|e| StoreError::invalid(format!("导入模型 {model} 的价格失败：{e}")))?;
        report.prices += 1;
    }

    for token in &config.tokens {
        let hash = token.key_sha256.trim().to_ascii_lowercase();
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(StoreError::invalid(format!("令牌 {} 的 key_sha256 不是 64 位十六进制", token.name)));
        }
        if tx.query_row("SELECT 1 FROM tokens WHERE key_hash = ?1", [&hash], |_| Ok(())).optional()?.is_some() {
            report.skipped.push(format!("令牌 {}（数据库里已经有了）", token.name));
            continue;
        }
        let username = legacy_username(&token.owner);
        let user_id = match users::find_by_username(&tx, &username)? {
            Some(user) => user.id,
            None => {
                let owner: String = token.owner.trim().chars().take(64).collect();
                let new = NewUser {
                    display_name: if owner == username { String::new() } else { owner },
                    username,
                    team: token.team.clone(),
                    role: Role::User,
                    models: vec!["*".to_owned()],
                    password_hash: None,
                };
                report.users += 1;
                users::create(&tx, new)?.id
            }
        };
        tokens::insert(&tx, user_id, &token.name, &hash, LEGACY_KEY_HINT, token.models.clone(), token.enabled)
            .map_err(|e| StoreError::invalid(format!("导入令牌 {} 失败：{e}", token.name)))?;
        report.tokens += 1;
    }

    settings::set(&tx, LEGACY_CONFIG_IMPORTED, &now_rfc3339())?;
    tx.commit()?;
    Ok(Some(report))
}

/// 导入旧版的用量日志，已经导入过就返回 None。文件不存在就当作没有旧记录。
/// 原文件不改动。
pub fn legacy_usage_log(conn: &mut Connection, path: &Path) -> Result<Option<UsageImport>> {
    if settings::get(conn, LEGACY_USAGE_IMPORTED)?.is_some() {
        return Ok(None);
    }
    let file = match std::fs::File::open(path) {
        Ok(file) => Some(file),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let tx = conn.transaction()?;
    let mut report = UsageImport::default();
    // 按字节切行：写到一半的最后一行可能截断在一个汉字中间，不能让它导致整个导入失败
    for line in file.map(BufReader::new).into_iter().flat_map(|reader| reader.split(b'\n')) {
        let line = line?;
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        match serde_json::from_slice::<LegacyLine>(&line).ok().and_then(LegacyLine::into_record) {
            Some(mut record) => {
                (record.user_id, record.token_id) = link(&tx, &record.token, &record.owner)?;
                usage::insert(&tx, &record)?;
                report.records += 1;
            }
            None => report.skipped_lines += 1,
        }
    }
    settings::set(&tx, LEGACY_USAGE_IMPORTED, &now_rfc3339())?;
    tx.commit()?;
    Ok(Some(report))
}

/// 旧用量日志里的一行。
#[derive(Deserialize)]
struct LegacyLine {
    ts: String,
    request_id: String,
    token: String,
    owner: String,
    #[serde(default)]
    team: Option<String>,
    model: String,
    #[serde(default)]
    channel: Option<String>,
    #[serde(default)]
    stream: bool,
    outcome: String,
    #[serde(default)]
    http_status: u16,
    #[serde(default)]
    prompt_tokens: u64,
    #[serde(default)]
    completion_tokens: u64,
    #[serde(default)]
    estimated: bool,
    #[serde(default)]
    cost: f64,
    #[serde(default)]
    attempts: u32,
    #[serde(default)]
    latency_ms: u64,
    #[serde(default)]
    ttft_ms: Option<u64>,
    #[serde(default)]
    error: Option<String>,
}

impl LegacyLine {
    fn into_record(self) -> Option<UsageRecord> {
        let outcome = match self.outcome.as_str() {
            "ok" => Outcome::Ok,
            "upstream_error" => Outcome::UpstreamError,
            "client_disconnected" => Outcome::ClientDisconnected,
            _ => return None,
        };
        let mut record = UsageRecord::new(self.request_id, self.token, self.owner, self.team, self.model, self.stream);
        record.ts = usage::normalize_time(&self.ts).ok()?;
        record.channel = self.channel;
        record.outcome = outcome;
        record.http_status = self.http_status;
        record.prompt_tokens = self.prompt_tokens;
        record.completion_tokens = self.completion_tokens;
        record.estimated = self.estimated;
        record.cost = self.cost;
        record.attempts = self.attempts;
        record.latency_ms = self.latency_ms;
        record.ttft_ms = self.ttft_ms;
        record.error = self.error;
        Some(record)
    }
}

/// 旧记录对应到现在的账号和令牌：先按令牌名加用户名找，再按令牌名找（旧配置里令牌名不重复），
/// 最后只按用户名找账号。都找不到就不关联，页面上显示当时记下的名字。
fn link(conn: &Connection, token: &str, owner: &str) -> Result<(Option<i64>, Option<i64>)> {
    let username = legacy_username(owner);
    let by_both = conn
        .query_row(
            "SELECT tokens.user_id, tokens.id FROM tokens JOIN users ON users.id = tokens.user_id
             WHERE tokens.name = ?1 AND users.username = ?2",
            [token, &username],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((user_id, token_id)) = by_both {
        return Ok((Some(user_id), Some(token_id)));
    }
    let mut stmt = conn.prepare_cached("SELECT user_id, id FROM tokens WHERE name = ?1 AND key_hint = ?2 LIMIT 2")?;
    let by_name: Vec<(i64, i64)> = stmt
        .query_map([token, LEGACY_KEY_HINT], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    if let [(user_id, token_id)] = by_name[..] {
        return Ok((Some(user_id), Some(token_id)));
    }
    Ok((users::find_by_username(conn, &username)?.map(|user| user.id), None))
}

fn resolve_keys(channel: &ChannelConfig, env: &impl Fn(&str) -> Option<String>) -> Result<Vec<String>> {
    let mut keys = Vec::new();
    for key in &channel.keys {
        match key.strip_prefix("env:") {
            Some(var) => match env(var).filter(|v| !v.trim().is_empty()) {
                Some(value) => keys.push(value),
                None if channel.enabled => {
                    return Err(StoreError::invalid(format!("渠道 {} 需要的环境变量 {var} 没有设置", channel.name)));
                }
                None => {}
            },
            None => keys.push(key.clone()),
        }
    }
    Ok(keys)
}

/// 旧配置里的 owner 是随便写的名字，变成用户名：空白换成短横线，最多 32 个字。
fn legacy_username(owner: &str) -> String {
    let name: String =
        owner.trim().chars().map(|c| if c.is_whitespace() || c.is_control() { '-' } else { c }).take(32).collect();
    if name.is_empty() { "user".to_owned() } else { name }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;
    use crate::db::test_support::temp_db;
    use crate::snapshot::Snapshot;
    use crate::usage::UsageFilter;

    const KEY: &str = "sk-legacy-token";

    fn legacy_toml() -> String {
        format!(
            r#"
[[channels]]
name = "deepseek"
base_url = "https://api.deepseek.com/v1"
keys = ["env:DEEPSEEK_API_KEY", "sk-inline-000000000"]
models = {{ "deepseek/deepseek-flash" = "deepseek-flash" }}

[[channels]]
name = "off"
base_url = "https://off.example.com/v1"
keys = ["env:MISSING"]
models = {{ "off/x" = "x" }}
enabled = false

[models."deepseek/deepseek-flash"]
input_per_mtok = 2.0
output_per_mtok = 8.0

[[tokens]]
name = "admin"
owner = "管理员"
team = "平台组"
key_sha256 = "{hash}"
models = ["*"]
"#,
            hash = auth::hash_key(KEY)
        )
    }

    fn env(name: &str) -> Option<String> {
        (name == "DEEPSEEK_API_KEY").then(|| "sk-from-env-0000000".to_owned())
    }

    #[test]
    fn imports_the_legacy_config_once() {
        let (_dir, db) = temp_db();
        let secret = SecretKey::from_bytes(&[1; 32]);
        let config = GatewayConfig::from_toml(&legacy_toml()).unwrap();
        db.blocking(|c| {
            let report = legacy_config(c, &secret, &config, env)?.expect("第一次要导入");
            assert_eq!((report.channels, report.prices, report.users, report.tokens), (2, 1, 1, 1));
            assert!(legacy_config(c, &secret, &config, env)?.is_none(), "只导入一次");

            let (snapshot, warnings) = Snapshot::load(c, &secret)?;
            assert!(warnings.is_empty());
            assert_eq!(snapshot.router.models(), ["deepseek/deepseek-flash"], "停用的渠道也导入了，但不参与路由");
            let channel = &snapshot.router.candidates("deepseek/deepseek-flash")[0];
            assert_eq!(channel.next_key(), "sk-from-env-0000000", "env: 换成了环境变量的值");

            let principal = snapshot.auth.authenticate(KEY).expect("旧令牌继续能用");
            assert_eq!((principal.owner.as_str(), principal.team.as_deref()), ("管理员", Some("平台组")));
            let user = users::find_by_username(c, "管理员")?.unwrap();
            assert!(!user.has_password, "导入的账号没有密码");
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn a_missing_env_var_for_an_enabled_channel_aborts_the_import() {
        let (_dir, db) = temp_db();
        let secret = SecretKey::from_bytes(&[1; 32]);
        let config = GatewayConfig::from_toml(&legacy_toml()).unwrap();
        db.blocking(|c| {
            let error = legacy_config(c, &secret, &config, |_| None).unwrap_err();
            assert!(error.to_string().contains("DEEPSEEK_API_KEY"), "{error}");
            let channels: i64 = c.query_row("SELECT COUNT(*) FROM channels", [], |r| r.get(0))?;
            assert_eq!(channels, 0, "失败时什么都不留下");
            assert!(legacy_config(c, &secret, &config, env)?.is_some(), "补上环境变量后可以重新导入");
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn imports_the_legacy_usage_log() {
        let (dir, db) = temp_db();
        let secret = SecretKey::from_bytes(&[1; 32]);
        let config = GatewayConfig::from_toml(&legacy_toml()).unwrap();
        let path = dir.path().join("usage.jsonl");
        let mut file = std::fs::File::create(&path).unwrap();
        let line = |owner: &str, token: &str| {
            format!(
                r#"{{"ts":"2026-12-12T10:13:15.640Z","request_id":"r","token":"{token}","owner":"{owner}","team":null,"model":"deepseek/deepseek-flash","channel":"deepseek","stream":true,"outcome":"ok","http_status":200,"prompt_tokens":8,"completion_tokens":1,"estimated":false,"cost":0.00002,"attempts":1,"latency_ms":380,"ttft_ms":370,"error":null}}"#
            )
        };
        writeln!(file, "{}", line("管理员", "admin")).unwrap();
        writeln!(file, "{}", line("改过名的", "admin")).unwrap();
        writeln!(file, "{}", line("没人", "没有这个令牌")).unwrap();
        write!(file, "{{\"ts\":\"2026-12-12T10:13").unwrap(); // 写到一半的最后一行
        drop(file);

        db.blocking(|c| {
            legacy_config(c, &secret, &config, env)?;
            let report = legacy_usage_log(c, &path)?.unwrap();
            assert_eq!(report, UsageImport { records: 3, skipped_lines: 1 });
            assert!(legacy_usage_log(c, &path)?.is_none(), "只导入一次");

            let user = users::find_by_username(c, "管理员")?.unwrap();
            let mine = usage::totals(c, &UsageFilter { user_id: Some(user.id), ..Default::default() })?;
            assert_eq!(mine.requests, 2, "按令牌名关联：owner 改过名也能对上");
            assert_eq!(usage::totals(c, &UsageFilter::default())?.requests, 3);
            Ok(())
        })
        .unwrap();
        assert!(path.exists(), "原文件不动");
    }

    #[test]
    fn missing_usage_log_counts_as_nothing_to_import() {
        let (dir, db) = temp_db();
        db.blocking(|c| {
            assert_eq!(legacy_usage_log(c, &dir.path().join("none.jsonl"))?, Some(UsageImport::default()));
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn turns_owners_into_usernames() {
        assert_eq!(legacy_username(" 张 三 "), "张-三");
        assert_eq!(legacy_username(""), "user");
        assert_eq!(legacy_username(&"x".repeat(40)).len(), 32);
    }
}

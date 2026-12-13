//! 渠道（一个上游账号）：在管理页增删改，API key 加密后存进数据库。

use std::collections::BTreeMap;

use router::{ChannelConfig, Protocol};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::crypto::SecretKey;
use crate::db::{from_json, now_rfc3339, to_json};
use crate::error::{Result, StoreError, conflict_as};

const MAX_KEYS: usize = 64;
const MAX_TIMEOUT_SECS: u64 = 3600;

/// 管理页看到的渠道。key 只显示开头和末尾几位。
#[derive(Debug, Clone, Serialize)]
pub struct ChannelView {
    pub id: i64,
    pub name: String,
    pub base_url: String,
    pub keys: Vec<String>,
    /// key 解不开时的说明（比如加密密钥换了），这时 keys 为空
    pub keys_error: Option<String>,
    pub priority: i32,
    pub weight: u32,
    /// 对外模型名 → 这个渠道里的真实模型名
    pub models: BTreeMap<String, String>,
    pub response_timeout_secs: u64,
    pub idle_timeout_secs: u64,
    pub enabled: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// 新建或修改渠道时提交的内容。修改时整个替换，key 按 `keep_keys` 和 `add_keys` 拼起来。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelInput {
    pub name: String,
    /// 例如 https://api.deepseek.com/v1，网关会在后面拼上 /chat/completions
    pub base_url: String,
    /// 数字越大越优先；同一优先级内按权重分配流量
    #[serde(default)]
    pub priority: i32,
    #[serde(default = "default_weight")]
    pub weight: u32,
    #[serde(default)]
    pub models: BTreeMap<String, String>,
    /// 流式：等第一块数据的最长时间；非流式：等完整响应的最长时间
    #[serde(default = "default_response_timeout")]
    pub response_timeout_secs: u64,
    /// 流式输出时，两块数据之间最长能隔多久
    #[serde(default = "default_idle_timeout")]
    pub idle_timeout_secs: u64,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// 修改时保留原来的哪几个 key（按原来列表里的位置，从 0 开始）
    #[serde(default)]
    pub keep_keys: Vec<usize>,
    /// 新加的 key
    #[serde(default)]
    pub add_keys: Vec<String>,
}

fn default_weight() -> u32 {
    1
}

fn default_response_timeout() -> u64 {
    600
}

fn default_idle_timeout() -> u64 {
    300
}

fn default_enabled() -> bool {
    true
}

/// 数据库里的一行，key 还是密文。
struct Stored {
    id: i64,
    name: String,
    base_url: String,
    keys: Vec<u8>,
    priority: i32,
    weight: u32,
    models: BTreeMap<String, String>,
    response_timeout_secs: u64,
    idle_timeout_secs: u64,
    enabled: bool,
    created_at: String,
    updated_at: String,
}

const SELECT: &str = "SELECT id, name, base_url, keys, priority, weight, models, response_timeout_secs,
            idle_timeout_secs, enabled, created_at, updated_at
     FROM channels";

fn from_row(row: &Row<'_>) -> rusqlite::Result<Stored> {
    Ok(Stored {
        id: row.get(0)?,
        name: row.get(1)?,
        base_url: row.get(2)?,
        keys: row.get(3)?,
        priority: row.get(4)?,
        weight: row.get(5)?,
        models: from_json(&row.get::<_, String>(6)?, "channels.models")?,
        response_timeout_secs: row.get(7)?,
        idle_timeout_secs: row.get(8)?,
        enabled: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
    })
}

impl Stored {
    fn keys(&self, secret: &SecretKey) -> Result<Vec<String>> {
        let plaintext = secret.open(&self.keys)?;
        serde_json::from_slice(&plaintext).map_err(|e| StoreError::Crypto(format!("key 列表格式不对: {e}")))
    }

    fn view(self, secret: &SecretKey) -> ChannelView {
        let (keys, keys_error) = match self.keys(secret) {
            Ok(keys) => (keys.iter().map(|k| auth::key_hint(k)).collect(), None),
            Err(_) => (Vec::new(), Some(undecryptable().to_owned())),
        };
        ChannelView {
            id: self.id,
            name: self.name,
            base_url: self.base_url,
            keys,
            keys_error,
            priority: self.priority,
            weight: self.weight,
            models: self.models,
            response_timeout_secs: self.response_timeout_secs,
            idle_timeout_secs: self.idle_timeout_secs,
            enabled: self.enabled,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }

    fn config(&self, secret: &SecretKey) -> Result<ChannelConfig> {
        Ok(ChannelConfig {
            name: self.name.clone(),
            protocol: Protocol::OpenaiCompat,
            base_url: self.base_url.clone(),
            keys: self.keys(secret)?,
            priority: self.priority,
            weight: self.weight,
            models: self.models.clone(),
            response_timeout_secs: self.response_timeout_secs,
            idle_timeout_secs: self.idle_timeout_secs,
            enabled: self.enabled,
        })
    }
}

fn undecryptable() -> &'static str {
    "key 解不开：加密密钥（FERROUTE_SECRET_KEY 或 secret.key）可能换过了，请删掉旧 key 重新填写"
}

pub fn list(conn: &Connection, secret: &SecretKey) -> Result<Vec<ChannelView>> {
    let mut stmt = conn.prepare(&format!("{SELECT} ORDER BY priority DESC, id"))?;
    let rows = stmt.query_map([], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows.into_iter().map(|row| row.view(secret)).collect())
}

pub fn get(conn: &Connection, secret: &SecretKey, id: i64) -> Result<ChannelView> {
    Ok(load(conn, id)?.view(secret))
}

/// 解密后的完整配置，比如测试渠道能不能连通时用。
pub fn config(conn: &Connection, secret: &SecretKey, id: i64) -> Result<ChannelConfig> {
    load(conn, id)?.config(secret).map_err(|_| StoreError::invalid(undecryptable()))
}

pub fn create(conn: &Connection, secret: &SecretKey, input: ChannelInput) -> Result<ChannelView> {
    if !input.keep_keys.is_empty() {
        return Err(StoreError::invalid("新建渠道时不能保留旧 key"));
    }
    let config = draft(&input, input.add_keys.clone())?;
    let id = insert(conn, secret, &config)?;
    get(conn, secret, id)
}

pub fn update(conn: &Connection, secret: &SecretKey, id: i64, input: ChannelInput) -> Result<ChannelView> {
    let stored = load(conn, id)?;
    let mut keys = Vec::new();
    if !input.keep_keys.is_empty() {
        let existing = stored.keys(secret).map_err(|_| StoreError::invalid(undecryptable()))?;
        for &index in &input.keep_keys {
            let key = existing.get(index).ok_or_else(|| StoreError::invalid("要保留的 key 不存在，刷新页面再试"))?;
            keys.push(key.clone());
        }
    }
    keys.extend(input.add_keys.iter().cloned());
    let config = draft(&input, keys)?;
    conn.execute(
        "UPDATE channels SET name = ?2, base_url = ?3, keys = ?4, priority = ?5, weight = ?6, models = ?7,
             response_timeout_secs = ?8, idle_timeout_secs = ?9, enabled = ?10, updated_at = ?11
         WHERE id = ?1",
        params![
            id,
            config.name,
            config.base_url,
            seal_keys(secret, &config.keys),
            config.priority,
            config.weight,
            to_json(&config.models),
            config.response_timeout_secs,
            config.idle_timeout_secs,
            config.enabled,
            now_rfc3339()
        ],
    )
    .map_err(conflict_as(format!("已经有叫 {} 的渠道了", config.name)))?;
    get(conn, secret, id)
}

pub fn delete(conn: &Connection, id: i64) -> Result<()> {
    if conn.execute("DELETE FROM channels WHERE id = ?1", [id])? == 0 {
        return Err(StoreError::not_found("渠道不存在"));
    }
    Ok(())
}

/// 校验并插入一个渠道。导入旧配置时也用它。
pub(crate) fn insert(conn: &Connection, secret: &SecretKey, config: &ChannelConfig) -> Result<i64> {
    let config = validate(config.clone())?;
    let now = now_rfc3339();
    conn.execute(
        "INSERT INTO channels (name, protocol, base_url, keys, priority, weight, models, response_timeout_secs,
             idle_timeout_secs, enabled, created_at, updated_at)
         VALUES (?1, 'openai_compat', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
        params![
            config.name,
            config.base_url,
            seal_keys(secret, &config.keys),
            config.priority,
            config.weight,
            to_json(&config.models),
            config.response_timeout_secs,
            config.idle_timeout_secs,
            config.enabled,
            now
        ],
    )
    .map_err(conflict_as(format!("已经有叫 {} 的渠道了", config.name)))?;
    Ok(conn.last_insert_rowid())
}

pub(crate) fn exists(conn: &Connection, name: &str) -> Result<bool> {
    Ok(conn.query_row("SELECT 1 FROM channels WHERE name = ?1", [name.trim()], |_| Ok(())).optional()?.is_some())
}

/// 数据面要用的渠道：只取启用的。key 解不开的渠道跳过，返回的提醒要打到日志里。
pub(crate) fn enabled_configs(conn: &Connection, secret: &SecretKey) -> Result<(Vec<ChannelConfig>, Vec<String>)> {
    let mut stmt = conn.prepare(&format!("{SELECT} WHERE enabled = 1 ORDER BY id"))?;
    let rows = stmt.query_map([], from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut configs = Vec::new();
    let mut warnings = Vec::new();
    for row in rows {
        match row.config(secret) {
            Ok(config) => configs.push(config),
            Err(_) => warnings.push(format!("渠道 {} 先停用了：{}", row.name, undecryptable())),
        }
    }
    Ok((configs, warnings))
}

/// 每个模型挂在哪些渠道上（包括停用的渠道），给模型价格页用。不用解密 key。
pub(crate) fn model_map(conn: &Connection) -> Result<Vec<ChannelModels>> {
    let mut stmt = conn.prepare("SELECT name, enabled, models FROM channels ORDER BY priority DESC, id")?;
    let rows = stmt.query_map([], |row| {
        Ok(ChannelModels {
            name: row.get(0)?,
            enabled: row.get(1)?,
            models: from_json(&row.get::<_, String>(2)?, "channels.models")?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// 一个渠道上配的模型（对外模型名 → 上游模型名）。
pub(crate) struct ChannelModels {
    pub name: String,
    pub enabled: bool,
    pub models: BTreeMap<String, String>,
}

fn load(conn: &Connection, id: i64) -> Result<Stored> {
    conn.query_row(&format!("{SELECT} WHERE id = ?1"), [id], from_row)
        .optional()?
        .ok_or_else(|| StoreError::not_found("渠道不存在"))
}

fn seal_keys(secret: &SecretKey, keys: &[String]) -> Vec<u8> {
    secret.seal(to_json(&keys).as_bytes())
}

fn draft(input: &ChannelInput, keys: Vec<String>) -> Result<ChannelConfig> {
    validate(ChannelConfig {
        name: input.name.clone(),
        protocol: Protocol::OpenaiCompat,
        base_url: input.base_url.clone(),
        keys,
        priority: input.priority,
        weight: input.weight,
        models: input.models.clone(),
        response_timeout_secs: input.response_timeout_secs,
        idle_timeout_secs: input.idle_timeout_secs,
        enabled: input.enabled,
    })
}

/// 校验渠道，顺便整理格式：去掉首尾空白、重复的 key，base_url 末尾的斜杠。
fn validate(mut config: ChannelConfig) -> Result<ChannelConfig> {
    let invalid = |message: &str| Err(StoreError::invalid(message));

    config.name = config.name.trim().to_owned();
    if config.name.is_empty() || config.name.chars().count() > 64 || config.name.chars().any(char::is_control) {
        return invalid("渠道名要 1 到 64 个字");
    }

    config.base_url = config.base_url.trim().trim_end_matches('/').to_owned();
    let has_scheme = config.base_url.starts_with("http://") || config.base_url.starts_with("https://");
    if !has_scheme || config.base_url.contains(char::is_whitespace) {
        return invalid("接口地址要以 http:// 或 https:// 开头，比如 https://api.deepseek.com/v1");
    }

    let mut keys: Vec<String> = Vec::new();
    for key in &config.keys {
        let key = key.trim();
        if key.contains(|c: char| c.is_whitespace() || c.is_control()) {
            return invalid("key 里不能有空格或换行；多个 key 请分开填");
        }
        if !key.is_empty() && !keys.iter().any(|k| k == key) {
            keys.push(key.to_owned());
        }
    }
    if keys.len() > MAX_KEYS {
        return invalid("一个渠道最多 64 个 key");
    }
    config.keys = keys;

    let mut models = BTreeMap::new();
    for (public, upstream) in &config.models {
        let (public, upstream) = (public.trim(), upstream.trim());
        let bad = |name: &str| name.is_empty() || name.chars().any(|c| c.is_whitespace() || c.is_control());
        if bad(public) || bad(upstream) || public == "*" {
            return invalid("模型名不能为空，也不能有空格");
        }
        models.insert(public.to_owned(), upstream.to_owned());
    }
    config.models = models;

    if config.weight == 0 {
        return invalid("权重至少是 1；不想用这个渠道就把它停用");
    }
    let timeouts = [config.response_timeout_secs, config.idle_timeout_secs];
    if timeouts.iter().any(|&t| t == 0 || t > MAX_TIMEOUT_SECS) {
        return invalid("超时时间要在 1 到 3600 秒之间");
    }
    if config.enabled && config.keys.is_empty() {
        return invalid("启用的渠道至少要有一个 key");
    }
    if config.enabled && config.models.is_empty() {
        return invalid("启用的渠道至少要配一个模型");
    }
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::temp_db;

    pub(crate) fn input(name: &str, keys: &[&str]) -> ChannelInput {
        ChannelInput {
            name: name.into(),
            base_url: " https://api.example.com/v1/ ".into(),
            priority: 0,
            weight: 1,
            models: BTreeMap::from([("vendor/model".into(), "model".into())]),
            response_timeout_secs: 600,
            idle_timeout_secs: 300,
            enabled: true,
            keep_keys: vec![],
            add_keys: keys.iter().map(|k| k.to_string()).collect(),
        }
    }

    #[test]
    fn stores_keys_encrypted_and_shows_only_hints() {
        let (_dir, db) = temp_db();
        let secret = SecretKey::from_bytes(&[1; 32]);
        db.blocking(|c| {
            let view = create(c, &secret, input("deepseek", &["sk-aaaaaaaaaaaaaaaa", " sk-aaaaaaaaaaaaaaaa", ""]))?;
            assert_eq!(view.base_url, "https://api.example.com/v1", "去掉空白和末尾的斜杠");
            assert_eq!(view.keys, ["sk-aaaa…aaaa"], "重复和空的 key 去掉，只显示开头末尾");

            let raw: Vec<u8> = c.query_row("SELECT keys FROM channels", [], |r| r.get(0))?;
            assert!(!String::from_utf8_lossy(&raw).contains("sk-aaaa"), "数据库里不能有明文");
            assert_eq!(config(c, &secret, view.id)?.keys, ["sk-aaaaaaaaaaaaaaaa"]);
            assert!(matches!(create(c, &secret, input("deepseek", &["k"])), Err(StoreError::Conflict(_))));
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn updates_keep_some_keys_and_add_others() {
        let (_dir, db) = temp_db();
        let secret = SecretKey::from_bytes(&[1; 32]);
        db.blocking(|c| {
            let view = create(c, &secret, input("a", &["key-one-0000000000", "key-two-0000000000"]))?;
            let mut change = input("a2", &["key-three-00000000"]);
            change.keep_keys = vec![1];
            let view = update(c, &secret, view.id, change)?;
            assert_eq!(view.name, "a2");
            assert_eq!(config(c, &secret, view.id)?.keys, ["key-two-0000000000", "key-three-00000000"]);

            let mut bad = input("a2", &[]);
            bad.keep_keys = vec![5];
            assert!(update(c, &secret, view.id, bad).is_err(), "保留不存在的 key 要报错");
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn a_changed_secret_key_is_reported_not_fatal() {
        let (_dir, db) = temp_db();
        db.blocking(|c| {
            create(c, &SecretKey::from_bytes(&[1; 32]), input("a", &["sk-0000000000000000"]))?;
            let other = SecretKey::from_bytes(&[2; 32]);
            let views = list(c, &other)?;
            assert!(views[0].keys.is_empty() && views[0].keys_error.is_some());
            let (configs, warnings) = enabled_configs(c, &other)?;
            assert!(configs.is_empty());
            assert_eq!(warnings.len(), 1);

            // 重新填 key 就恢复了
            let view = update(c, &other, views[0].id, input("a", &["sk-1111111111111111"]))?;
            assert!(view.keys_error.is_none());
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn validates_channels() {
        let (_dir, db) = temp_db();
        let secret = SecretKey::from_bytes(&[1; 32]);
        db.blocking(|c| {
            let cases = [
                ChannelInput { base_url: "ftp://x".into(), ..input("a", &["k"]) },
                ChannelInput { weight: 0, ..input("a", &["k"]) },
                ChannelInput { idle_timeout_secs: 0, ..input("a", &["k"]) },
                ChannelInput { models: BTreeMap::new(), ..input("a", &["k"]) },
                ChannelInput { models: BTreeMap::from([("a b".into(), "x".into())]), ..input("a", &["k"]) },
                input("a", &[]),
                input("a", &["has space"]),
                input(" ", &["k"]),
            ];
            for case in cases {
                assert!(matches!(create(c, &secret, case.clone()), Err(StoreError::Invalid(_))), "{case:?}");
            }
            // 停用的渠道可以先不填 key 和模型
            let draft = ChannelInput { enabled: false, models: BTreeMap::new(), ..input("draft", &[]) };
            create(c, &secret, draft)?;
            Ok(())
        })
        .unwrap();
    }
}

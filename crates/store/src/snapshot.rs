//! 数据面用的配置快照：令牌、渠道、价格都在内存里，请求路径上不查数据库。
//! 管理页每次改动后从数据库重新读一份，整体替换（见 apps/ferroute 里的 arc-swap）。

use std::collections::HashMap;

use auth::{Authenticator, ModelScope, TokenEntry};
use billing::Price;
use router::ChannelRouter;
use rusqlite::Connection;

use crate::crypto::SecretKey;
use crate::db::from_json;
use crate::error::Result;
use crate::{channels, prices};

#[derive(Debug, Default)]
pub struct Snapshot {
    pub auth: Authenticator,
    pub router: ChannelRouter,
    pub prices: HashMap<String, Price>,
}

impl Snapshot {
    /// 从数据库读出数据面要用的全部配置。返回的提醒（比如某个渠道的 key 解不开）要打到日志里。
    pub fn load(conn: &Connection, secret: &SecretKey) -> Result<(Self, Vec<String>)> {
        let (channels, warnings) = channels::enabled_configs(conn, secret)?;
        let snapshot = Self {
            auth: Authenticator::new(token_entries(conn)?),
            router: ChannelRouter::new(&channels),
            prices: prices::list(conn)?.into_iter().collect(),
        };
        Ok((snapshot, warnings))
    }

    pub fn price(&self, model: &str) -> Option<Price> {
        self.prices.get(model).copied()
    }

    /// 能调用、但没设价格的模型：用量会按 0 计费。
    pub fn unpriced_models(&self) -> Vec<&str> {
        self.router.models().into_iter().filter(|model| !self.prices.contains_key(*model)).collect()
    }
}

/// 可用的令牌：令牌和账号都是启用的。模型权限取账号和令牌的交集。
fn token_entries(conn: &Connection) -> Result<Vec<TokenEntry>> {
    let mut stmt = conn.prepare(
        "SELECT tokens.id, tokens.name, tokens.key_hash, tokens.models, users.id, users.username, users.team,
                users.models
         FROM tokens JOIN users ON users.id = tokens.user_id
         WHERE tokens.enabled = 1 AND users.enabled = 1",
    )?;
    let rows = stmt.query_map([], |row| {
        let token_models: Vec<String> = from_json(&row.get::<_, String>(3)?, "tokens.models")?;
        let user_models: Vec<String> = from_json(&row.get::<_, String>(7)?, "users.models")?;
        Ok(TokenEntry {
            id: row.get(0)?,
            name: row.get(1)?,
            key_sha256: row.get(2)?,
            user_id: row.get(4)?,
            owner: row.get(5)?,
            team: row.get(6)?,
            scope: ModelScope::from_list(&user_models).intersect(&ModelScope::from_list(&token_models)),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::channels::ChannelInput;
    use crate::db::test_support::temp_db;
    use crate::tokens::{self, TokenPatch};
    use crate::users::{self, NewUser, Role, UserPatch};

    #[test]
    fn builds_the_data_plane_view() {
        let (_dir, db) = temp_db();
        let secret = SecretKey::from_bytes(&[1; 32]);
        db.blocking(|c| {
            let user = users::create(
                c,
                NewUser {
                    username: "alice".into(),
                    display_name: String::new(),
                    team: Some("平台组".into()),
                    role: Role::User,
                    models: vec!["a/x".into(), "a/y".into()],
                    password_hash: None,
                },
            )?;
            let all = tokens::create(c, user.id, "all", vec!["*".into()])?;
            let narrow = tokens::create(c, user.id, "narrow", vec!["a/y".into(), "a/z".into()])?;
            let off = tokens::create(c, user.id, "off", vec!["*".into()])?;
            tokens::update(c, off.token.id, TokenPatch { enabled: Some(false), ..Default::default() })?;

            let channel = ChannelInput {
                name: "a".into(),
                base_url: "https://a.example.com/v1".into(),
                priority: 0,
                weight: 1,
                models: BTreeMap::from([("a/x".into(), "x".into()), ("a/y".into(), "y".into())]),
                response_timeout_secs: 600,
                idle_timeout_secs: 300,
                enabled: true,
                keep_keys: vec![],
                add_keys: vec!["sk-0000000000000000".into()],
            };
            channels::create(c, &secret, channel)?;
            prices::set(c, "a/x", Price { input_per_mtok: 1.0, output_per_mtok: 2.0 })?;

            let (snapshot, warnings) = Snapshot::load(c, &secret)?;
            assert!(warnings.is_empty());
            assert_eq!(snapshot.router.models(), ["a/x", "a/y"]);
            assert_eq!(snapshot.unpriced_models(), ["a/y"]);

            let principal = snapshot.auth.authenticate(&all.key).unwrap();
            assert_eq!((principal.owner.as_str(), principal.team.as_deref()), ("alice", Some("平台组")));
            assert!(principal.can_use("a/x") && !principal.can_use("a/z"), "账号没开的模型，令牌也用不了");
            let principal = snapshot.auth.authenticate(&narrow.key).unwrap();
            assert!(principal.can_use("a/y") && !principal.can_use("a/x") && !principal.can_use("a/z"));
            assert!(snapshot.auth.authenticate(&off.key).is_none(), "停用的令牌不能用");

            users::update(c, user.id, UserPatch { enabled: Some(false), ..Default::default() })?;
            let (snapshot, _) = Snapshot::load(c, &secret)?;
            assert!(snapshot.auth.is_empty(), "停用的账号，令牌都不能用");
            Ok(())
        })
        .unwrap();
    }
}

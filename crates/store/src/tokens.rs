//! 调 API 用的令牌。使用者可以自己建多个（比如每个项目一个），随时停用或删除。

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::db::{from_json, now_rfc3339, to_json};
use crate::error::{Result, StoreError, conflict_as};
use crate::users::{clean_models, clean_text};

/// 每个账号最多能有多少个令牌。
pub const MAX_PER_USER: i64 = 50;

#[derive(Debug, Clone, Serialize)]
pub struct Token {
    pub id: i64,
    pub user_id: i64,
    pub username: String,
    pub name: String,
    /// 只露出开头和末尾几位，比如 sk-1a2b…9f0e
    pub key_hint: String,
    /// 在账号允许的范围里再收窄，["*"] 表示不收窄
    pub models: Vec<String>,
    pub enabled: bool,
    pub created_at: String,
    pub last_used_at: Option<String>,
}

/// 新建的令牌，带明文。明文只在这时候给一次。
#[derive(Debug, Serialize)]
pub struct CreatedToken {
    pub token: Token,
    pub key: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenPatch {
    pub name: Option<String>,
    pub models: Option<Vec<String>>,
    pub enabled: Option<bool>,
}

const SELECT: &str = "SELECT tokens.id, tokens.user_id, users.username, tokens.name, tokens.key_hint, tokens.models,
            tokens.enabled, tokens.created_at,
            (SELECT MAX(usage.ts) FROM usage WHERE usage.token_id = tokens.id)
     FROM tokens JOIN users ON users.id = tokens.user_id";

fn from_row(row: &Row<'_>) -> rusqlite::Result<Token> {
    Ok(Token {
        id: row.get(0)?,
        user_id: row.get(1)?,
        username: row.get(2)?,
        name: row.get(3)?,
        key_hint: row.get(4)?,
        models: from_json(&row.get::<_, String>(5)?, "tokens.models")?,
        enabled: row.get(6)?,
        created_at: row.get(7)?,
        last_used_at: row.get(8)?,
    })
}

/// 新建令牌，返回明文。
pub fn create(conn: &Connection, user_id: i64, name: &str, models: Vec<String>) -> Result<CreatedToken> {
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM tokens WHERE user_id = ?1", [user_id], |r| r.get(0))?;
    if count >= MAX_PER_USER {
        return Err(StoreError::invalid(format!("每个账号最多 {MAX_PER_USER} 个令牌，先删掉不用的")));
    }
    let key = auth::generate_key();
    let id = insert(conn, user_id, name, &auth::hash_key(&key), &auth::key_hint(&key), models, true)?;
    Ok(CreatedToken { token: get(conn, id)?, key })
}

/// 插入一条令牌记录（哈希由调用方算好）。导入旧配置时也用它。
pub(crate) fn insert(
    conn: &Connection,
    user_id: i64,
    name: &str,
    key_hash: &str,
    key_hint: &str,
    models: Vec<String>,
    enabled: bool,
) -> Result<i64> {
    let name = clean_name(name)?;
    let models = token_models(models)?;
    conn.execute(
        "INSERT INTO tokens (user_id, name, key_hash, key_hint, models, enabled, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![user_id, name, key_hash.to_ascii_lowercase(), key_hint, to_json(&models), enabled, now_rfc3339()],
    )
    .map_err(|error| {
        let message = if error.to_string().contains("key_hash") {
            "这个令牌已经存在".to_owned()
        } else {
            format!("已经有叫 {name} 的令牌了")
        };
        conflict_as(message)(error)
    })?;
    Ok(conn.last_insert_rowid())
}

/// 列出令牌：给了 `user_id` 只列这个账号的，否则列全部。
pub fn list(conn: &Connection, user_id: Option<i64>) -> Result<Vec<Token>> {
    let mut stmt = conn
        .prepare(&format!("{SELECT} WHERE (?1 IS NULL OR tokens.user_id = ?1) ORDER BY users.username, tokens.id"))?;
    let rows = stmt.query_map([user_id], from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn get(conn: &Connection, id: i64) -> Result<Token> {
    conn.query_row(&format!("{SELECT} WHERE tokens.id = ?1"), [id], from_row)
        .optional()?
        .ok_or_else(|| StoreError::not_found("令牌不存在"))
}

pub fn update(conn: &Connection, id: i64, patch: TokenPatch) -> Result<Token> {
    let mut token = get(conn, id)?;
    if let Some(name) = &patch.name {
        token.name = clean_name(name)?;
    }
    if let Some(models) = patch.models {
        token.models = token_models(models)?;
    }
    if let Some(enabled) = patch.enabled {
        token.enabled = enabled;
    }
    conn.execute(
        "UPDATE tokens SET name = ?2, models = ?3, enabled = ?4 WHERE id = ?1",
        params![id, token.name, to_json(&token.models), token.enabled],
    )
    .map_err(conflict_as(format!("已经有叫 {} 的令牌了", token.name)))?;
    get(conn, id)
}

pub fn delete(conn: &Connection, id: i64) -> Result<()> {
    if conn.execute("DELETE FROM tokens WHERE id = ?1", [id])? == 0 {
        return Err(StoreError::not_found("令牌不存在"));
    }
    Ok(())
}

/// 令牌的模型范围：不填就是不收窄，账号能用什么令牌就能用什么。
fn token_models(models: Vec<String>) -> Result<Vec<String>> {
    if models.iter().all(|m| m.trim().is_empty()) { Ok(vec!["*".to_owned()]) } else { clean_models(models) }
}

fn clean_name(name: &str) -> Result<String> {
    let name = clean_text(name, "令牌名", 64)?;
    if name.is_empty() {
        return Err(StoreError::invalid("给令牌起个名字，比如用在哪个项目上"));
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::temp_db;
    use crate::users::{self, NewUser, Role};

    fn user(c: &Connection, name: &str) -> i64 {
        let new = NewUser {
            username: name.into(),
            display_name: String::new(),
            team: None,
            role: Role::User,
            models: vec!["*".into()],
            password_hash: None,
        };
        users::create(c, new).unwrap().id
    }

    #[test]
    fn creates_lists_updates_and_deletes_tokens() {
        let (_dir, db) = temp_db();
        db.blocking(|c| {
            let (alice, bob) = (user(c, "alice"), user(c, "bob"));
            let created = create(c, alice, " 笔记本 ", vec![])?;
            assert!(created.key.starts_with("sk-"));
            assert_eq!(created.token.name, "笔记本");
            assert_eq!(created.token.models, ["*"], "不填模型就是不收窄");
            assert!(created.token.key_hint.starts_with(&created.key[..7]));
            let stored: String = c.query_row("SELECT key_hash FROM tokens", [], |r| r.get(0))?;
            assert_eq!(stored, auth::hash_key(&created.key), "只存哈希");

            assert!(matches!(create(c, alice, "笔记本", vec![]), Err(StoreError::Conflict(_))));
            create(c, bob, "笔记本", vec![])?; // 不同账号可以同名
            assert_eq!(list(c, Some(alice))?.len(), 1);
            assert_eq!(list(c, None)?.len(), 2);

            let patch = TokenPatch { enabled: Some(false), models: Some(vec!["m".into()]), ..Default::default() };
            let token = update(c, created.token.id, patch)?;
            assert!(!token.enabled);
            assert_eq!(token.models, ["m"]);

            delete(c, token.id)?;
            assert!(matches!(get(c, token.id), Err(StoreError::NotFound(_))));
            assert!(create(c, alice, " ", vec![]).is_err(), "名字不能为空");
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn limits_tokens_per_user() {
        let (_dir, db) = temp_db();
        db.blocking(|c| {
            let alice = user(c, "alice");
            for i in 0..MAX_PER_USER {
                create(c, alice, &format!("t{i}"), vec![])?;
            }
            assert!(matches!(create(c, alice, "one-more", vec![]), Err(StoreError::Invalid(_))));
            Ok(())
        })
        .unwrap();
    }
}

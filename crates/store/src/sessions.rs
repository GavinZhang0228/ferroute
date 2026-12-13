//! 网页登录的会话。cookie 里放随机数，数据库只存它的哈希。
//!
//! 有效期 7 天，期间用过就顺延（最多一天写一次数据库）。

use rusqlite::{Connection, OptionalExtension, params};

use crate::db::unix_now;
use crate::error::Result;
use crate::users::{self, User};

pub const LIFETIME_SECS: i64 = 7 * 24 * 3600;
/// 剩余有效期少于这个值时顺延
const RENEW_BELOW_SECS: i64 = LIFETIME_SECS - 24 * 3600;

/// 新建会话，返回 cookie 的值。顺便清掉过期的会话。
pub fn create(conn: &Connection, user_id: i64) -> Result<String> {
    let now = unix_now();
    conn.execute("DELETE FROM sessions WHERE expires_at <= ?1", [now])?;
    let raw = auth::generate_session_id();
    conn.execute(
        "INSERT INTO sessions (id_hash, user_id, expires_at) VALUES (?1, ?2, ?3)",
        params![auth::hash_key(&raw), user_id, now + LIFETIME_SECS],
    )?;
    Ok(raw)
}

/// 用 cookie 的值找到登录的账号。会话过期、账号停用或者没有密码都算没登录。
pub fn lookup(conn: &Connection, raw: &str) -> Result<Option<User>> {
    let hash = auth::hash_key(raw);
    let found = conn
        .query_row(
            &format!(
                "SELECT sessions.expires_at, {} FROM sessions JOIN users ON users.id = sessions.user_id
                 WHERE sessions.id_hash = ?1",
                users::COLUMNS
            ),
            [&hash],
            |row| Ok((row.get::<_, i64>(0)?, users::from_row(row, 1)?)),
        )
        .optional()?;
    let Some((expires_at, user)) = found else {
        return Ok(None);
    };
    let now = unix_now();
    if expires_at <= now || !user.enabled || !user.has_password {
        conn.execute("DELETE FROM sessions WHERE id_hash = ?1", [&hash])?;
        return Ok(None);
    }
    if expires_at - now < RENEW_BELOW_SECS {
        conn.execute("UPDATE sessions SET expires_at = ?2 WHERE id_hash = ?1", params![hash, now + LIFETIME_SECS])?;
    }
    Ok(Some(user))
}

/// 退出登录。
pub fn delete(conn: &Connection, raw: &str) -> Result<()> {
    conn.execute("DELETE FROM sessions WHERE id_hash = ?1", [auth::hash_key(raw)])?;
    Ok(())
}

/// 让这个账号在别处的登录全部失效，比如改密码之后。`keep` 是当前这次登录，保留。
pub fn delete_for_user(conn: &Connection, user_id: i64, keep: Option<&str>) -> Result<()> {
    let keep = keep.map(auth::hash_key).unwrap_or_default();
    conn.execute("DELETE FROM sessions WHERE user_id = ?1 AND id_hash != ?2", params![user_id, keep])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::temp_db;
    use crate::users::{NewUser, Role, UserPatch};

    #[test]
    fn sessions_follow_the_account() {
        let (_dir, db) = temp_db();
        db.blocking(|c| {
            let new = NewUser {
                username: "alice".into(),
                display_name: String::new(),
                team: None,
                role: Role::User,
                models: vec!["*".into()],
                password_hash: Some("hash".into()),
            };
            let alice = users::create(c, new)?;
            let a = create(c, alice.id)?;
            let b = create(c, alice.id)?;
            assert_eq!(lookup(c, &a)?.unwrap().id, alice.id);
            assert!(lookup(c, "not-a-session")?.is_none());

            delete_for_user(c, alice.id, Some(&a))?;
            assert!(lookup(c, &a)?.is_some(), "当前这次登录保留");
            assert!(lookup(c, &b)?.is_none(), "别处的登录失效");

            // 过期
            c.execute("UPDATE sessions SET expires_at = 0", [])?;
            assert!(lookup(c, &a)?.is_none());

            // 停用账号会被踢下线
            let c2 = create(c, alice.id)?;
            users::update(c, alice.id, UserPatch { enabled: Some(false), ..Default::default() })?;
            assert!(lookup(c, &c2)?.is_none());

            // 退出登录
            users::update(c, alice.id, UserPatch { enabled: Some(true), ..Default::default() })?;
            let d = create(c, alice.id)?;
            delete(c, &d)?;
            assert!(lookup(c, &d)?.is_none());
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn renews_sessions_that_are_in_use() {
        let (_dir, db) = temp_db();
        db.blocking(|c| {
            let (admin, _) = users::ensure_admin(c, "admin", "hash")?;
            let raw = create(c, admin.id)?;
            let soon = unix_now() + 3600;
            c.execute("UPDATE sessions SET expires_at = ?1", [soon])?;
            assert!(lookup(c, &raw)?.is_some());
            let expires: i64 = c.query_row("SELECT expires_at FROM sessions", [], |r| r.get(0))?;
            assert!(expires > soon + LIFETIME_SECS / 2, "用过之后顺延到 7 天");
            Ok(())
        })
        .unwrap();
    }
}

//! 账号。管理员在网页上开账号；第一个管理员用 `ferroute set-admin` 创建。

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};

use crate::db::{from_json, now_rfc3339, to_json};
use crate::error::{Result, StoreError, conflict_as};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Admin,
    User,
}

impl Role {
    fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::User => "user",
        }
    }

    fn parse(text: &str) -> Self {
        if text == "admin" { Self::Admin } else { Self::User }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub display_name: String,
    pub team: Option<String>,
    pub role: Role,
    /// 允许调用的模型，["*"] 表示全部
    pub models: Vec<String>,
    pub enabled: bool,
    /// 没设密码的账号不能登录网页（比如从旧配置文件导入的使用者）
    pub has_password: bool,
    pub created_at: String,
}

impl User {
    pub fn is_admin(&self) -> bool {
        self.role == Role::Admin
    }
}

/// 管理页的用户列表多带一个令牌数。
#[derive(Debug, Clone, Serialize)]
pub struct UserRow {
    #[serde(flatten)]
    pub user: User,
    pub token_count: i64,
}

pub(crate) const COLUMNS: &str = "users.id, users.username, users.display_name, users.team, users.role, users.models, \
     users.enabled, users.password_hash IS NOT NULL, users.created_at";

/// 从第 `base` 列开始读出一个用户（列的顺序同 [`COLUMNS`]）。
pub(crate) fn from_row(row: &Row<'_>, base: usize) -> rusqlite::Result<User> {
    Ok(User {
        id: row.get(base)?,
        username: row.get(base + 1)?,
        display_name: row.get(base + 2)?,
        team: row.get(base + 3)?,
        role: Role::parse(&row.get::<_, String>(base + 4)?),
        models: from_json(&row.get::<_, String>(base + 5)?, "users.models")?,
        enabled: row.get(base + 6)?,
        has_password: row.get(base + 7)?,
        created_at: row.get(base + 8)?,
    })
}

pub struct NewUser {
    pub username: String,
    pub display_name: String,
    pub team: Option<String>,
    pub role: Role,
    pub models: Vec<String>,
    pub password_hash: Option<String>,
}

/// 修改账号：只改给出的字段。`team` 给空字符串表示清空。
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserPatch {
    pub username: Option<String>,
    pub display_name: Option<String>,
    pub team: Option<String>,
    pub role: Option<Role>,
    pub models: Option<Vec<String>>,
    pub enabled: Option<bool>,
}

pub fn create(conn: &Connection, new: NewUser) -> Result<User> {
    let username = clean_username(&new.username)?;
    let display_name = clean_text(&new.display_name, "显示名", 64)?;
    let team = clean_optional(new.team.as_deref(), "团队", 64)?;
    let models = clean_models(new.models)?;
    conn.execute(
        "INSERT INTO users (username, display_name, team, role, password_hash, models, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![username, display_name, team, new.role.as_str(), new.password_hash, to_json(&models), now_rfc3339()],
    )
    .map_err(conflict_as(format!("用户名 {username} 已经被占用")))?;
    get(conn, conn.last_insert_rowid())
}

pub fn get(conn: &Connection, id: i64) -> Result<User> {
    conn.query_row(&format!("SELECT {COLUMNS} FROM users WHERE id = ?1"), [id], |row| from_row(row, 0))
        .optional()?
        .ok_or_else(|| StoreError::not_found("用户不存在"))
}

pub fn find_by_username(conn: &Connection, username: &str) -> Result<Option<User>> {
    Ok(conn
        .query_row(&format!("SELECT {COLUMNS} FROM users WHERE username = ?1"), [username.trim()], |row| {
            from_row(row, 0)
        })
        .optional()?)
}

/// 登录用：找到账号和密码哈希。没设密码的账号找不到。
pub fn find_for_login(conn: &Connection, username: &str) -> Result<Option<(User, String)>> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT {COLUMNS}, users.password_hash FROM users WHERE username = ?1 AND password_hash IS NOT NULL"
            ),
            [username.trim()],
            |row| Ok((from_row(row, 0)?, row.get(9)?)),
        )
        .optional()?)
}

pub fn password_hash(conn: &Connection, id: i64) -> Result<Option<String>> {
    conn.query_row("SELECT password_hash FROM users WHERE id = ?1", [id], |row| row.get(0))
        .optional()?
        .ok_or_else(|| StoreError::not_found("用户不存在"))
}

pub fn list(conn: &Connection) -> Result<Vec<UserRow>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS}, (SELECT COUNT(*) FROM tokens WHERE tokens.user_id = users.id)
         FROM users ORDER BY users.role = 'admin' DESC, users.id"
    ))?;
    let rows = stmt.query_map([], |row| Ok(UserRow { user: from_row(row, 0)?, token_count: row.get(9)? }))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// 修改账号。不允许把最后一个能登录的管理员降级或停用。停用的账号会被踢下线。
pub fn update(conn: &mut Connection, id: i64, patch: UserPatch) -> Result<User> {
    keep_an_admin(conn, |tx| {
        let mut user = get(tx, id)?;
        if let Some(username) = &patch.username {
            user.username = clean_username(username)?;
        }
        if let Some(display_name) = &patch.display_name {
            user.display_name = clean_text(display_name, "显示名", 64)?;
        }
        if let Some(team) = &patch.team {
            user.team = clean_optional(Some(team), "团队", 64)?;
        }
        if let Some(role) = patch.role {
            user.role = role;
        }
        if let Some(models) = patch.models {
            user.models = clean_models(models)?;
        }
        if let Some(enabled) = patch.enabled {
            user.enabled = enabled;
        }
        tx.execute(
            "UPDATE users SET username = ?2, display_name = ?3, team = ?4, role = ?5, models = ?6, enabled = ?7
             WHERE id = ?1",
            params![
                id,
                user.username,
                user.display_name,
                user.team,
                user.role.as_str(),
                to_json(&user.models),
                user.enabled
            ],
        )
        .map_err(conflict_as(format!("用户名 {} 已经被占用", user.username)))?;
        if !user.enabled {
            tx.execute("DELETE FROM sessions WHERE user_id = ?1", [id])?;
        }
        Ok(user)
    })
}

/// 设置密码（哈希由调用方算好）。
pub fn set_password(conn: &Connection, id: i64, password_hash: &str) -> Result<()> {
    let changed = conn.execute("UPDATE users SET password_hash = ?2 WHERE id = ?1", params![id, password_hash])?;
    if changed == 0 {
        return Err(StoreError::not_found("用户不存在"));
    }
    Ok(())
}

/// 删除账号，连同它的令牌和登录会话。历史用量保留。
pub fn delete(conn: &mut Connection, id: i64) -> Result<()> {
    keep_an_admin(conn, |tx| {
        if tx.execute("DELETE FROM users WHERE id = ?1", [id])? == 0 {
            return Err(StoreError::not_found("用户不存在"));
        }
        Ok(())
    })
}

/// 把账号设为管理员并设置密码；账号不存在就创建。返回账号和是否新建。
/// 给 `ferroute set-admin` 用：第一次部署时创建管理员，或者忘记密码时重置。
pub fn ensure_admin(conn: &mut Connection, username: &str, password_hash: &str) -> Result<(User, bool)> {
    let tx = conn.transaction()?;
    let result = match find_by_username(&tx, username)? {
        Some(user) => {
            tx.execute(
                "UPDATE users SET role = 'admin', enabled = 1, password_hash = ?2 WHERE id = ?1",
                params![user.id, password_hash],
            )?;
            (get(&tx, user.id)?, false)
        }
        None => {
            let new = NewUser {
                username: username.to_owned(),
                display_name: String::new(),
                team: None,
                role: Role::Admin,
                models: vec!["*".to_owned()],
                password_hash: Some(password_hash.to_owned()),
            };
            (create(&tx, new)?, true)
        }
    };
    tx.commit()?;
    Ok(result)
}

/// 有没有能登录的管理员。没有的话，启动时提示用 `ferroute set-admin` 创建。
pub fn has_usable_admin(conn: &Connection) -> Result<bool> {
    Ok(usable_admins(conn)? > 0)
}

/// 能登录的管理员数量：启用、有密码。
fn usable_admins(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT COUNT(*) FROM users WHERE role = 'admin' AND enabled = 1 AND password_hash IS NOT NULL",
        [],
        |row| row.get(0),
    )
}

/// 在事务里执行修改；修改前有能登录的管理员、修改后一个都没有了，就撤销修改。
fn keep_an_admin<T>(conn: &mut Connection, change: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
    let tx = conn.transaction()?;
    let before = usable_admins(&tx)?;
    let result = change(&tx)?;
    if before > 0 && usable_admins(&tx)? == 0 {
        return Err(StoreError::invalid("至少要保留一个能登录的管理员"));
    }
    tx.commit()?;
    Ok(result)
}

/// 用户名：1 到 32 个字，不能有空白和控制字符。登录时不区分英文大小写。
pub fn clean_username(username: &str) -> Result<String> {
    let username = username.trim();
    let len = username.chars().count();
    if len == 0 || len > 32 || username.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(StoreError::invalid("用户名要 1 到 32 个字，不能有空格"));
    }
    Ok(username.to_owned())
}

pub(crate) fn clean_text(text: &str, field: &str, max: usize) -> Result<String> {
    let text = text.trim();
    if text.chars().count() > max || text.chars().any(char::is_control) {
        return Err(StoreError::invalid(format!("{field}最多 {max} 个字")));
    }
    Ok(text.to_owned())
}

pub(crate) fn clean_optional(text: Option<&str>, field: &str, max: usize) -> Result<Option<String>> {
    let text = clean_text(text.unwrap_or_default(), field, max)?;
    Ok((!text.is_empty()).then_some(text))
}

/// 模型列表：去掉空白和重复；有 "*" 就只留 "*"。不能为空。
pub(crate) fn clean_models(models: Vec<String>) -> Result<Vec<String>> {
    let mut cleaned: Vec<String> = Vec::new();
    for model in models {
        let model = model.trim();
        if model.chars().any(|c| c.is_whitespace() || c.is_control()) || model.chars().count() > 128 {
            return Err(StoreError::invalid(format!("模型名不对：{model}")));
        }
        if !model.is_empty() && !cleaned.iter().any(|m| m == model) {
            cleaned.push(model.to_owned());
        }
    }
    if cleaned.iter().any(|m| m == "*") {
        return Ok(vec!["*".to_owned()]);
    }
    if cleaned.is_empty() {
        return Err(StoreError::invalid("至少要选一个模型，不限制就选全部模型"));
    }
    Ok(cleaned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::temp_db;

    pub(crate) fn new_user(username: &str, role: Role, password_hash: Option<&str>) -> NewUser {
        NewUser {
            username: username.into(),
            display_name: format!("{username} 的名字"),
            team: Some("平台组".into()),
            role,
            models: vec!["*".into()],
            password_hash: password_hash.map(Into::into),
        }
    }

    #[test]
    fn creates_finds_and_updates_users() {
        let (_dir, db) = temp_db();
        db.blocking(|c| {
            let alice = create(c, new_user("alice", Role::User, Some("hash")))?;
            assert_eq!((alice.username.as_str(), alice.has_password), ("alice", true));
            assert!(matches!(create(c, new_user("ALICE", Role::User, None)), Err(StoreError::Conflict(_))));
            assert!(find_for_login(c, " Alice ")?.is_some(), "登录不区分大小写，前后空格去掉");

            let patch = UserPatch {
                team: Some(String::new()),
                models: Some(vec![" a ".into(), "b".into(), "a".into()]),
                ..Default::default()
            };
            let alice = update(c, alice.id, patch)?;
            assert_eq!(alice.team, None, "空字符串表示清空团队");
            assert_eq!(alice.models, ["a", "b"]);
            assert!(update(c, alice.id, UserPatch { models: Some(vec![]), ..Default::default() }).is_err());

            let bob = create(c, new_user("bob", Role::User, None))?;
            assert!(find_for_login(c, "bob")?.is_none(), "没设密码不能登录");
            assert_eq!(list(c)?.len(), 2);
            delete(c, bob.id)?;
            assert!(matches!(get(c, bob.id), Err(StoreError::NotFound(_))));
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn keeps_at_least_one_usable_admin() {
        let (_dir, db) = temp_db();
        db.blocking(|c| {
            let admin = create(c, new_user("admin", Role::Admin, Some("hash")))?;
            let demote = UserPatch { role: Some(Role::User), ..Default::default() };
            assert!(update(c, admin.id, demote).is_err());
            let disable = UserPatch { enabled: Some(false), ..Default::default() };
            assert!(update(c, admin.id, disable).is_err());
            assert!(delete(c, admin.id).is_err());
            assert!(get(c, admin.id)?.is_admin(), "失败的修改要撤销");

            create(c, new_user("admin2", Role::Admin, Some("hash")))?;
            update(c, admin.id, UserPatch { role: Some(Role::User), ..Default::default() })?;
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn ensure_admin_creates_or_promotes() {
        let (_dir, db) = temp_db();
        db.blocking(|c| {
            let (admin, created) = ensure_admin(c, "root", "h1")?;
            assert!(created && admin.is_admin() && admin.has_password);

            let bob = create(c, new_user("bob", Role::User, None))?;
            update(c, bob.id, UserPatch { enabled: Some(false), ..Default::default() })?;
            let (bob, created) = ensure_admin(c, "bob", "h2")?;
            assert!(!created && bob.is_admin() && bob.enabled && bob.has_password);
            assert_eq!(password_hash(c, bob.id)?.as_deref(), Some("h2"));
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn validates_input() {
        assert!(clean_username("  ").is_err());
        assert!(clean_username("has space").is_err());
        assert_eq!(clean_username(" 张三 ").unwrap(), "张三");
        assert_eq!(clean_models(vec!["a".into(), "*".into()]).unwrap(), ["*"]);
        assert!(clean_models(vec!["a b".into()]).is_err());
    }
}

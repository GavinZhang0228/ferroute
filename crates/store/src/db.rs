//! SQLite 数据库：打开、升级表结构、在阻塞线程里执行查询。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::Connection;

use crate::error::{Result, StoreError};

/// 按顺序执行的表结构升级脚本。只能在末尾追加，不能改已经发布的脚本。
const MIGRATIONS: &[&str] = &[include_str!("migrations/001_init.sql")];

/// 数据库句柄。控制台的查询共用一个连接（量很小），用量写入任务另开一个连接。
#[derive(Clone)]
pub struct Database {
    path: PathBuf,
    conn: Arc<Mutex<Connection>>,
}

impl Database {
    /// 打开（必要时创建）数据库文件，并把表结构升级到最新。
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        let mut conn = connect(path)?;
        migrate(&mut conn)?;
        Ok(Self { path: path.to_owned(), conn: Arc::new(Mutex::new(conn)) })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 另开一个连接，给需要长期占用连接的后台任务用。
    pub fn connect(&self) -> Result<Connection> {
        connect(&self.path)
    }

    /// 在阻塞线程池里用共享连接执行，不占用异步运行时的线程。
    pub async fn call<T, F>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&mut Connection) -> Result<T> + Send + 'static,
        T: Send + 'static,
    {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn.lock().unwrap_or_else(PoisonError::into_inner);
            f(&mut conn)
        })
        .await
        .map_err(|e| StoreError::Internal(format!("数据库任务异常退出: {e}")))?
    }

    /// 直接在当前线程执行，给命令行工具和测试用。
    pub fn blocking<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        f(&mut conn)
    }
}

fn connect(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path)?;
    // 用量写入和控制台查询是两个连接，写锁被占用时等一会儿再报错
    conn.busy_timeout(Duration::from_secs(5))?;
    // WAL：读写互不阻塞；NORMAL 在 WAL 下不会损坏数据库，断电时最多丢最后几笔
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", true)?;
    Ok(conn)
}

fn migrate(conn: &mut Connection) -> Result<()> {
    let current: usize = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if current > MIGRATIONS.len() {
        return Err(StoreError::invalid(format!(
            "数据库是新版本的 ferroute 创建的（表结构版本 {current}），请升级 ferroute"
        )));
    }
    for (index, sql) in MIGRATIONS.iter().enumerate().skip(current) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", index + 1)?;
        tx.commit()?;
    }
    Ok(())
}

/// 当前时间，RFC 3339 格式、UTC、精确到毫秒。按字符串排序就是按时间排序。
pub fn now_rfc3339() -> String {
    humantime::format_rfc3339_millis(SystemTime::now()).to_string()
}

pub(crate) fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// 把 JSON 字符串列解析成值；列里的数据是程序自己写的，解析失败说明数据库被手工改坏了。
pub(crate) fn from_json<T: serde::de::DeserializeOwned>(text: &str, column: &str) -> rusqlite::Result<T> {
    serde_json::from_str(text).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, format!("{column}: {e}").into())
    })
}

pub(crate) fn to_json(value: &impl serde::Serialize) -> String {
    serde_json::to_string(value).expect("序列化内存里的值不会失败")
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    /// 临时目录里的数据库。返回的 TempDir 要一直持有，丢掉时目录会被删除。
    pub fn temp_db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("ferroute.db")).unwrap();
        (dir, db)
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::temp_db;
    use super::*;

    #[test]
    fn creates_the_schema_once() {
        let (dir, db) = temp_db();
        let version: usize = db.blocking(|c| Ok(c.pragma_query_value(None, "user_version", |r| r.get(0))?)).unwrap();
        assert_eq!(version, MIGRATIONS.len());
        drop(db);
        // 再打开一次：已经是最新版本，不会重复建表
        let db = Database::open(&dir.path().join("ferroute.db")).unwrap();
        let tables: i64 = db
            .blocking(|c| {
                Ok(c.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'users'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(tables, 1);
    }

    #[test]
    fn refuses_databases_from_newer_versions() {
        let (dir, db) = temp_db();
        db.blocking(|c| Ok(c.pragma_update(None, "user_version", 999)?)).unwrap();
        drop(db);
        let error = Database::open(&dir.path().join("ferroute.db")).err().unwrap();
        assert!(error.to_string().contains("升级 ferroute"), "{error}");
    }

    #[tokio::test]
    async fn runs_queries_off_the_async_threads() {
        let (_dir, db) = temp_db();
        let one: i64 = db.call(|c| Ok(c.query_row("SELECT 1", [], |r| r.get(0))?)).await.unwrap();
        assert_eq!(one, 1);
    }
}

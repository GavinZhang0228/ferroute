//! 设置和内部标记（键值对）。

use rusqlite::{Connection, OptionalExtension, params};

use crate::error::{Result, StoreError};

/// 页面上显示费用用的货币符号。价格本身不区分币种，填什么单位就是什么单位。
pub const CURRENCY: &str = "currency";
pub const DEFAULT_CURRENCY: &str = "¥";

/// 旧配置文件里的渠道、价格、令牌已经导入数据库的时间。
pub(crate) const LEGACY_CONFIG_IMPORTED: &str = "legacy_config_imported_at";
/// 旧版用量日志（JSON Lines）已经导入数据库的时间。
pub(crate) const LEGACY_USAGE_IMPORTED: &str = "legacy_usage_imported_at";

pub fn get(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| row.get(0)).optional()?)
}

pub fn set(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

pub fn currency(conn: &Connection) -> Result<String> {
    Ok(get(conn, CURRENCY)?.unwrap_or_else(|| DEFAULT_CURRENCY.to_owned()))
}

pub fn set_currency(conn: &Connection, currency: &str) -> Result<String> {
    let currency = currency.trim();
    if currency.is_empty() || currency.chars().count() > 8 || currency.chars().any(char::is_control) {
        return Err(StoreError::invalid("货币符号要填 1 到 8 个字，比如 ¥、$、元"));
    }
    set(conn, CURRENCY, currency)?;
    Ok(currency.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::temp_db;

    #[test]
    fn stores_values_and_defaults_the_currency() {
        let (_dir, db) = temp_db();
        db.blocking(|c| {
            assert_eq!(currency(c)?, "¥");
            assert_eq!(set_currency(c, " $ ")?, "$");
            assert_eq!(currency(c)?, "$");
            assert!(set_currency(c, "").is_err());
            set(c, "k", "1")?;
            set(c, "k", "2")?;
            assert_eq!(get(c, "k")?.as_deref(), Some("2"));
            Ok(())
        })
        .unwrap();
    }
}

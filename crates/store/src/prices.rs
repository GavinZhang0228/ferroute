//! 模型单价：每百万 token 的价格，用来算每次调用的费用。

use std::collections::BTreeMap;

use billing::Price;
use rusqlite::{Connection, params};
use serde::Serialize;

use crate::channels;
use crate::error::{Result, StoreError};

/// 模型价格页的一行：模型挂在哪些渠道上、价格是多少。
#[derive(Debug, Clone, Serialize)]
pub struct ModelRow {
    pub model: String,
    pub channels: Vec<ChannelRef>,
    pub price: Option<Price>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChannelRef {
    pub name: String,
    pub enabled: bool,
    /// 这个渠道里的真实模型名
    pub upstream: String,
}

pub fn list(conn: &Connection) -> Result<BTreeMap<String, Price>> {
    let mut stmt = conn.prepare("SELECT model, input_per_mtok, output_per_mtok FROM prices")?;
    let rows = stmt
        .query_map([], |row| Ok((row.get(0)?, Price { input_per_mtok: row.get(1)?, output_per_mtok: row.get(2)? })))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn set(conn: &Connection, model: &str, price: Price) -> Result<()> {
    let model = model.trim();
    if model.is_empty() || model.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(StoreError::invalid("模型名不能为空，也不能有空格"));
    }
    let valid = |v: f64| v.is_finite() && (0.0..=1_000_000.0).contains(&v);
    if !valid(price.input_per_mtok) || !valid(price.output_per_mtok) {
        return Err(StoreError::invalid("价格要填 0 或正数"));
    }
    conn.execute(
        "INSERT INTO prices (model, input_per_mtok, output_per_mtok) VALUES (?1, ?2, ?3)
         ON CONFLICT (model) DO UPDATE SET input_per_mtok = excluded.input_per_mtok,
             output_per_mtok = excluded.output_per_mtok",
        params![model, price.input_per_mtok, price.output_per_mtok],
    )?;
    Ok(())
}

pub fn delete(conn: &Connection, model: &str) -> Result<()> {
    if conn.execute("DELETE FROM prices WHERE model = ?1", [model])? == 0 {
        return Err(StoreError::not_found("这个模型没有设置价格"));
    }
    Ok(())
}

/// 所有模型：渠道里配了的（包括停用的渠道）加上设了价格的，按名字排序。
pub fn catalog(conn: &Connection) -> Result<Vec<ModelRow>> {
    let mut rows: BTreeMap<String, ModelRow> = BTreeMap::new();
    for channel in channels::model_map(conn)? {
        for (model, upstream) in channel.models {
            let row = rows.entry(model.clone()).or_insert_with(|| ModelRow { model, channels: vec![], price: None });
            row.channels.push(ChannelRef { name: channel.name.clone(), enabled: channel.enabled, upstream });
        }
    }
    for (model, price) in list(conn)? {
        rows.entry(model.clone()).or_insert_with(|| ModelRow { model, channels: vec![], price: None }).price =
            Some(price);
    }
    Ok(rows.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channels::ChannelInput;
    use crate::crypto::SecretKey;
    use crate::db::test_support::temp_db;

    #[test]
    fn lists_models_from_channels_and_prices() {
        let (_dir, db) = temp_db();
        let secret = SecretKey::from_bytes(&[1; 32]);
        db.blocking(|c| {
            let channel = ChannelInput {
                name: "ds".into(),
                base_url: "https://api.deepseek.com/v1".into(),
                priority: 0,
                weight: 1,
                models: BTreeMap::from([("deepseek/deepseek-flash".into(), "deepseek-flash".into())]),
                response_timeout_secs: 600,
                idle_timeout_secs: 300,
                enabled: true,
                keep_keys: vec![],
                add_keys: vec!["sk-0000000000000000".into()],
            };
            channels::create(c, &secret, channel)?;
            set(c, "deepseek/deepseek-flash", Price { input_per_mtok: 2.0, output_per_mtok: 8.0 })?;
            set(c, "old/model", Price { input_per_mtok: 1.0, output_per_mtok: 1.0 })?;
            set(c, "old/model", Price { input_per_mtok: 1.5, output_per_mtok: 1.0 })?;
            assert!(set(c, "x", Price { input_per_mtok: -1.0, output_per_mtok: 0.0 }).is_err());
            assert!(set(c, "x", Price { input_per_mtok: f64::NAN, output_per_mtok: 0.0 }).is_err());

            let catalog = catalog(c)?;
            assert_eq!(catalog.len(), 2);
            assert_eq!(catalog[0].model, "deepseek/deepseek-flash");
            assert_eq!(catalog[0].channels[0].upstream, "deepseek-flash");
            assert!(catalog[1].channels.is_empty(), "只设了价格、没有渠道的模型也列出来");
            assert_eq!(catalog[1].price.unwrap().input_per_mtok, 1.5);

            delete(c, "old/model")?;
            assert!(delete(c, "old/model").is_err());
            Ok(())
        })
        .unwrap();
    }
}

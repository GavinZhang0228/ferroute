//! 存储：SQLite 数据库（账号、令牌、渠道、价格、用量），渠道 key 的加密，以及数据面用的内存快照。
//!
//! 配置文件只放启动参数；旧版写在配置文件里的渠道、价格和令牌，第一次启动时导入数据库（见 [`import`]）。
//! 各模块的函数都是同步的，接收一个数据库连接；在异步代码里通过 [`Database::call`] 调用。

pub mod channels;
mod config;
mod crypto;
mod db;
mod error;
pub mod import;
pub mod prices;
pub mod sessions;
pub mod settings;
mod snapshot;
pub mod tokens;
pub mod usage;
pub mod users;

pub use config::{ConfigError, DatabaseConfig, GatewayConfig, ServerConfig, TokenConfig, UsageLogConfig};
pub use crypto::{KeySource, SECRET_KEY_ENV, SecretKey};
pub use db::{Database, now_rfc3339};
pub use error::{Result, StoreError};
pub use rusqlite::Connection;
pub use snapshot::Snapshot;

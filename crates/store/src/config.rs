//! 配置文件（TOML）：只放启动参数，比如监听地址、数据库位置。
//!
//! 渠道、价格、令牌在网页上管理，存在数据库里。旧版本把它们写在配置文件里，
//! 第一次启动新版本时会导入数据库（见 import 模块），之后配置文件里的这几段不再读取。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use billing::Price;
use router::ChannelConfig;
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GatewayConfig {
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub database: DatabaseConfig,

    // 以下是旧版配置，只在第一次启动时导入数据库
    #[serde(default)]
    pub usage_log: UsageLogConfig,
    #[serde(default)]
    pub channels: Vec<ChannelConfig>,
    #[serde(default)]
    pub models: BTreeMap<String, Price>,
    #[serde(default)]
    pub tokens: Vec<TokenConfig>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ServerConfig {
    pub listen: String,
    /// 请求体上限（MB）。带图片或长上下文的请求可能很大，axum 默认只有 2MB。
    pub max_body_mb: usize,
    /// 连接上游的超时（秒）
    pub connect_timeout_secs: u64,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self { listen: "127.0.0.1:8080".into(), max_body_mb: 32, connect_timeout_secs: 10 }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DatabaseConfig {
    /// SQLite 数据库文件：账号、令牌、渠道、价格、用量都在里面
    pub path: PathBuf,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self { path: "data/ferroute.db".into() }
    }
}

impl DatabaseConfig {
    /// 没设置环境变量 FERROUTE_SECRET_KEY 时，渠道 key 的加密密钥放在数据库旁边的这个文件里。
    pub fn secret_key_file(&self) -> PathBuf {
        self.path.with_file_name("secret.key")
    }
}

/// 旧版的用量日志（JSON Lines），第一次启动时导入数据库。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct UsageLogConfig {
    pub path: PathBuf,
}

impl Default for UsageLogConfig {
    fn default() -> Self {
        Self { path: "data/usage.jsonl".into() }
    }
}

/// 旧版配置文件里的令牌。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenConfig {
    pub name: String,
    pub owner: String,
    #[serde(default)]
    pub team: Option<String>,
    pub key_sha256: String,
    #[serde(default = "all_models")]
    pub models: Vec<String>,
    #[serde(default = "enabled")]
    pub enabled: bool,
}

fn all_models() -> Vec<String> {
    vec!["*".to_owned()]
}

fn enabled() -> bool {
    true
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("读取配置文件 {path} 失败: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("配置文件格式错误: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("配置有误: {0}")]
    Invalid(String),
}

impl GatewayConfig {
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text =
            std::fs::read_to_string(path).map_err(|source| ConfigError::Read { path: path.to_owned(), source })?;
        Self::from_toml(&text)
    }

    pub fn from_toml(text: &str) -> Result<Self, ConfigError> {
        let config: Self = toml::from_str(text)?;
        if config.server.max_body_mb == 0 {
            return Err(ConfigError::Invalid("[server] max_body_mb 至少是 1".into()));
        }
        if config.database.path.as_os_str().is_empty() {
            return Err(ConfigError::Invalid("[database] path 不能为空".into()));
        }
        Ok(config)
    }

    /// 配置文件里有没有旧版的渠道、价格、令牌。
    pub fn has_legacy_data(&self) -> bool {
        !self.channels.is_empty() || !self.models.is_empty() || !self.tokens.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = include_str!("../../../config.example.toml");

    #[test]
    fn example_config_is_valid() {
        let config = GatewayConfig::from_toml(EXAMPLE).expect("示例配置应该能直接用");
        assert!(!config.has_legacy_data(), "示例配置里不再写渠道和令牌");
        assert_eq!(config.database.secret_key_file(), PathBuf::from("data/secret.key"));
    }

    #[test]
    fn defaults_and_validation() {
        let config = GatewayConfig::from_toml("").unwrap();
        assert_eq!(config.server.listen, "127.0.0.1:8080");
        assert_eq!(config.database.path, PathBuf::from("data/ferroute.db"));
        assert!(GatewayConfig::from_toml("[server]\nmax_body_mb = 0").is_err());
        assert!(GatewayConfig::from_toml("[server]\nunknown = 1").is_err(), "写错的字段要报错");
    }

    #[test]
    fn still_reads_legacy_sections() {
        let text = r#"
[[channels]]
name = "a"
base_url = "https://a.example.com/v1"
keys = ["env:A_KEY"]
models = { "a/x" = "x" }

[models."a/x"]
input_per_mtok = 1.0
output_per_mtok = 2.0

[[tokens]]
name = "t"
owner = "alice"
key_sha256 = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
"#;
        let config = GatewayConfig::from_toml(text).unwrap();
        assert!(config.has_legacy_data());
        assert_eq!(config.tokens[0].models, ["*"]);
    }
}

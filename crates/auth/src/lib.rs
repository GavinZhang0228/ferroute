//! 鉴权：API 令牌的校验和模型权限，网页账号的密码哈希。
//!
//! 数据库里只存令牌和会话的 SHA-256 哈希，明文只在生成时显示一次。

pub mod password;

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use sha2::{Digest, Sha256};

/// 能调用哪些模型。列表里有 "*" 表示全部。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelScope {
    All,
    Only(BTreeSet<String>),
}

impl ModelScope {
    pub fn from_list(models: &[String]) -> Self {
        if models.iter().any(|m| m == "*") { Self::All } else { Self::Only(models.iter().cloned().collect()) }
    }

    pub fn allows(&self, model: &str) -> bool {
        match self {
            Self::All => true,
            Self::Only(models) => models.contains(model),
        }
    }

    /// 两个范围的交集：账号允许的模型里，令牌又可以再收窄。
    pub fn intersect(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::All, scope) | (scope, Self::All) => scope.clone(),
            (Self::Only(a), Self::Only(b)) => Self::Only(a.intersection(b).cloned().collect()),
        }
    }
}

/// 一个可用的令牌（已经排除了停用的令牌和停用的账号）。
#[derive(Debug, Clone)]
pub struct TokenEntry {
    pub id: i64,
    /// 令牌名，用于日志和报表，比如 "laptop"
    pub name: String,
    pub user_id: i64,
    /// 账号的用户名
    pub owner: String,
    /// 账号所属团队，用于成本分摊
    pub team: Option<String>,
    /// 令牌明文的 SHA-256（十六进制）
    pub key_sha256: String,
    /// 账号允许的模型和令牌允许的模型取交集之后的结果
    pub scope: ModelScope,
}

/// 通过鉴权的调用方。
#[derive(Debug)]
pub struct Principal {
    pub token_id: i64,
    pub token_name: String,
    pub user_id: i64,
    pub owner: String,
    pub team: Option<String>,
    scope: ModelScope,
}

impl Principal {
    pub fn can_use(&self, model: &str) -> bool {
        self.scope.allows(model)
    }
}

/// 令牌表。整份放在内存里，请求路径上不查数据库。
#[derive(Debug, Default)]
pub struct Authenticator {
    by_hash: HashMap<String, Arc<Principal>>,
}

impl Authenticator {
    pub fn new(tokens: Vec<TokenEntry>) -> Self {
        let by_hash = tokens
            .into_iter()
            .map(|t| {
                let principal = Principal {
                    token_id: t.id,
                    token_name: t.name,
                    user_id: t.user_id,
                    owner: t.owner,
                    team: t.team,
                    scope: t.scope,
                };
                (t.key_sha256.to_ascii_lowercase(), Arc::new(principal))
            })
            .collect();
        Self { by_hash }
    }

    pub fn authenticate(&self, raw_key: &str) -> Option<Arc<Principal>> {
        self.by_hash.get(&hash_key(raw_key)).cloned()
    }

    pub fn len(&self) -> usize {
        self.by_hash.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_hash.is_empty()
    }
}

/// 计算令牌（或会话 cookie）明文的哈希，数据库里存的就是它。
pub fn hash_key(raw_key: &str) -> String {
    hex::encode(Sha256::digest(raw_key.as_bytes()))
}

/// 生成一个新令牌的明文：`sk-` 加 48 位十六进制随机数。
pub fn generate_key() -> String {
    format!("sk-{}", hex::encode(rand::random::<[u8; 24]>()))
}

/// 网页登录会话的 cookie 值：64 位十六进制随机数。
pub fn generate_session_id() -> String {
    hex::encode(rand::random::<[u8; 32]>())
}

/// 令牌在页面上显示的样子：只露出开头和末尾几位，方便认出是哪一个。
pub fn key_hint(raw_key: &str) -> String {
    let chars: Vec<char> = raw_key.chars().collect();
    if chars.len() <= 12 {
        return "…".to_owned();
    }
    let head: String = chars[..7].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}…{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn models(list: &[&str]) -> Vec<String> {
        list.iter().map(|m| m.to_string()).collect()
    }

    fn token(id: i64, key: &str, scope: ModelScope) -> TokenEntry {
        TokenEntry {
            id,
            name: format!("token-{id}"),
            user_id: 7,
            owner: "alice".into(),
            team: Some("platform".into()),
            key_sha256: hash_key(key).to_uppercase(), // 大小写都应该认
            scope,
        }
    }

    #[test]
    fn authenticates_by_hash_and_checks_models() {
        let auth = Authenticator::new(vec![
            token(1, "sk-1", ModelScope::from_list(&models(&["deepseek/deepseek-flash"]))),
            token(2, "sk-2", ModelScope::from_list(&models(&["*"]))),
        ]);
        let limited = auth.authenticate("sk-1").unwrap();
        assert_eq!((limited.token_id, limited.user_id, limited.owner.as_str()), (1, 7, "alice"));
        assert!(limited.can_use("deepseek/deepseek-flash"));
        assert!(!limited.can_use("qwen/qwen-plus"));
        assert!(auth.authenticate("sk-2").unwrap().can_use("anything"));
        assert!(auth.authenticate("sk-wrong").is_none());
    }

    #[test]
    fn scopes_intersect() {
        let all = ModelScope::All;
        let ab = ModelScope::from_list(&models(&["a", "b"]));
        let bc = ModelScope::from_list(&models(&["b", "c"]));
        assert_eq!(all.intersect(&ab), ab);
        assert_eq!(ab.intersect(&all), ab);
        assert_eq!(ab.intersect(&bc), ModelScope::from_list(&models(&["b"])));
        assert!(!ab.intersect(&ModelScope::from_list(&[])).allows("a"), "空列表什么都不能用");
    }

    #[test]
    fn generated_secrets_are_random_and_well_formed() {
        let (a, b) = (generate_key(), generate_key());
        assert_ne!(a, b);
        assert!(a.starts_with("sk-") && a.len() == 3 + 48);
        assert_eq!(hash_key(&a).len(), 64);
        assert_eq!(generate_session_id().len(), 64);
    }

    #[test]
    fn key_hints_hide_the_middle() {
        assert_eq!(key_hint("sk-0123456789abcdef"), "sk-0123…cdef");
        assert_eq!(key_hint("short"), "…");
    }
}

//! 渠道配置和路由：一个模型可以挂在多个渠道上，按优先级和权重排出尝试顺序。

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde::Deserialize;

/// 渠道使用的接口协议。目前只实现了 OpenAI 兼容协议。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    #[default]
    OpenaiCompat,
}

/// 配置文件里的一个渠道（一个上游账号）。
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelConfig {
    pub name: String,
    #[serde(default)]
    pub protocol: Protocol,
    /// 例如 https://api.deepseek.com/v1，网关会在后面拼上 /chat/completions
    pub base_url: String,
    /// API key 列表，轮流使用。写成 "env:变量名" 表示从环境变量读取
    pub keys: Vec<String>,
    /// 数字越大越优先；同一优先级内按权重分配流量
    #[serde(default)]
    pub priority: i32,
    #[serde(default = "default_weight")]
    pub weight: u32,
    /// 对外模型名 → 这个渠道里的真实模型名
    pub models: BTreeMap<String, String>,
    /// 流式：等第一块数据的最长时间；非流式：等完整响应的最长时间
    #[serde(default = "default_response_timeout")]
    pub response_timeout_secs: u64,
    /// 流式输出时，两块数据之间最长能隔多久
    #[serde(default = "default_idle_timeout")]
    pub idle_timeout_secs: u64,
    #[serde(default = "enabled")]
    pub enabled: bool,
}

fn default_weight() -> u32 {
    1
}

fn default_response_timeout() -> u64 {
    600
}

fn default_idle_timeout() -> u64 {
    300
}

fn enabled() -> bool {
    true
}

// 手写 Debug：打印配置时不能把 API key 带出来
impl fmt::Debug for ChannelConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChannelConfig")
            .field("name", &self.name)
            .field("protocol", &self.protocol)
            .field("base_url", &self.base_url)
            .field("keys", &format_args!("<{} 个，已隐藏>", self.keys.len()))
            .field("priority", &self.priority)
            .field("weight", &self.weight)
            .field("models", &self.models)
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

/// 运行时的渠道。
#[derive(Debug)]
pub struct Channel {
    config: ChannelConfig,
    next_key: AtomicUsize,
}

impl Channel {
    pub fn new(config: ChannelConfig) -> Self {
        Self { config, next_key: AtomicUsize::new(0) }
    }

    pub fn name(&self) -> &str {
        &self.config.name
    }

    pub fn protocol(&self) -> Protocol {
        self.config.protocol
    }

    pub fn base_url(&self) -> &str {
        self.config.base_url.trim_end_matches('/')
    }

    /// 对外模型名在这个渠道里对应的真实模型名。
    pub fn upstream_model(&self, model: &str) -> Option<&str> {
        self.config.models.get(model).map(String::as_str)
    }

    /// 轮流取 key。配置加载时已经保证启用的渠道至少有一个 key。
    pub fn next_key(&self) -> &str {
        let keys = &self.config.keys;
        let i = self.next_key.fetch_add(1, Ordering::Relaxed);
        keys.get(i % keys.len().max(1)).map_or("", String::as_str)
    }

    pub fn response_timeout(&self) -> Duration {
        Duration::from_secs(self.config.response_timeout_secs)
    }

    pub fn idle_timeout(&self) -> Duration {
        Duration::from_secs(self.config.idle_timeout_secs)
    }
}

/// 模型 → 渠道列表。整份放在内存里，配置变更时整体替换。
#[derive(Debug, Default)]
pub struct ChannelRouter {
    by_model: HashMap<String, Vec<Arc<Channel>>>,
}

impl ChannelRouter {
    /// 停用的渠道直接跳过。
    pub fn new(channels: &[ChannelConfig]) -> Self {
        let mut by_model: HashMap<String, Vec<Arc<Channel>>> = HashMap::new();
        for config in channels.iter().filter(|c| c.enabled) {
            let channel = Arc::new(Channel::new(config.clone()));
            for model in config.models.keys() {
                by_model.entry(model.clone()).or_default().push(Arc::clone(&channel));
            }
        }
        Self { by_model }
    }

    /// 所有能路由的模型名（已排序）。
    pub fn models(&self) -> Vec<&str> {
        let mut models: Vec<&str> = self.by_model.keys().map(String::as_str).collect();
        models.sort_unstable();
        models
    }

    /// 这个模型的渠道尝试顺序：优先级高的在前，同一优先级内按权重随机排列。
    pub fn candidates(&self, model: &str) -> Vec<Arc<Channel>> {
        self.candidates_with(model, rand::random::<f64>)
    }

    /// 同 [`Self::candidates`]，随机数由调用方提供，方便测试。
    pub fn candidates_with(&self, model: &str, mut random: impl FnMut() -> f64) -> Vec<Arc<Channel>> {
        let Some(channels) = self.by_model.get(model) else {
            return Vec::new();
        };
        // 加权随机排列（Efraimidis–Spirakis）：每个渠道取 u^(1/w)，从大到小排，
        // 权重越大越容易排在前面。
        let mut keyed: Vec<(i32, f64, &Arc<Channel>)> = channels
            .iter()
            .map(|channel| {
                let u = random().clamp(f64::MIN_POSITIVE, 1.0);
                let weight = f64::from(channel.config.weight.max(1));
                (channel.config.priority, u.powf(1.0 / weight), channel)
            })
            .collect();
        keyed.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.total_cmp(&a.1)));
        keyed.into_iter().map(|(_, _, channel)| Arc::clone(channel)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(name: &str, priority: i32, weight: u32) -> ChannelConfig {
        ChannelConfig {
            name: name.into(),
            protocol: Protocol::OpenaiCompat,
            base_url: format!("https://{name}.example.com/v1/"),
            keys: vec![format!("{name}-key-1"), format!("{name}-key-2")],
            priority,
            weight,
            models: BTreeMap::from([("m".to_owned(), format!("{name}-model"))]),
            response_timeout_secs: 600,
            idle_timeout_secs: 300,
            enabled: true,
        }
    }

    fn names(channels: &[Arc<Channel>]) -> Vec<&str> {
        channels.iter().map(|c| c.name()).collect()
    }

    #[test]
    fn higher_priority_always_comes_first() {
        let router = ChannelRouter::new(&[channel("backup", 0, 100), channel("primary", 10, 1)]);
        for _ in 0..100 {
            assert_eq!(names(&router.candidates("m")), ["primary", "backup"]);
        }
    }

    #[test]
    fn same_priority_is_split_by_weight() {
        let router = ChannelRouter::new(&[channel("big", 0, 3), channel("small", 0, 1)]);
        let rounds = 20_000;
        let big_first = (0..rounds).filter(|_| router.candidates("m")[0].name() == "big").count();
        let ratio = big_first as f64 / rounds as f64;
        assert!((0.70..0.80).contains(&ratio), "权重 3:1 时 big 应约 75% 排第一，实际 {ratio}");
    }

    #[test]
    fn disabled_channels_and_unknown_models() {
        let mut off = channel("off", 0, 1);
        off.enabled = false;
        let router = ChannelRouter::new(&[off, channel("on", 0, 1)]);
        assert_eq!(names(&router.candidates("m")), ["on"]);
        assert!(router.candidates("nope").is_empty());
        assert_eq!(router.models(), ["m"]);
    }

    #[test]
    fn channel_basics() {
        let channel = Channel::new(channel("a", 0, 1));
        assert_eq!(channel.base_url(), "https://a.example.com/v1");
        assert_eq!(channel.upstream_model("m"), Some("a-model"));
        let keys: Vec<&str> = (0..4).map(|_| channel.next_key()).collect();
        assert_eq!(keys, ["a-key-1", "a-key-2", "a-key-1", "a-key-2"]);
        assert!(!format!("{:?}", channel).contains("a-key-1"), "Debug 输出不能包含 key");
    }
}

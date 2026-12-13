//! 各家大模型 API 的协议类型和解析工具。
//!
//! 这个 crate 只做纯数据处理，不碰网络和文件，方便单独测试。
//! 目前只有 OpenAI Chat Completions 协议；以后加 Anthropic Messages、
//! 内部统一格式（IR）和协议之间的互相转换，也放在这里。

pub mod estimate;
pub mod openai;
pub mod sse;

pub use estimate::TokenEstimator;
pub use openai::Usage;

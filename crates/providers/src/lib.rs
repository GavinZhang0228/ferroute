//! 渠道适配器：把请求发给上游，并把各种失败归成两类——换渠道重试，或者直接返回给客户端。
//!
//! 按"协议"而不是按"厂商"写适配器：DeepSeek、通义千问、Kimi、智谱、豆包、vLLM
//! 都提供 OpenAI 兼容接口，共用 [`openai_compat`]。以后加 Anthropic、Gemini 再各写一个。

mod openai_compat;

use std::error::Error as StdError;
use std::fmt;
use std::io;
use std::pin::Pin;

use bytes::Bytes;
use futures_util::Stream;
use protocol::openai::ChatCompletionRequest;
use reqwest::StatusCode;
use reqwest::header::HeaderValue;
use router::{Channel, Protocol};

/// 上游响应体的字节流。
pub type ByteStream = Pin<Box<dyn Stream<Item = io::Result<Bytes>> + Send>>;

/// 一次成功的上游调用。
pub enum Upstream {
    /// 非流式：完整的响应
    Complete { status: StatusCode, content_type: Option<HeaderValue>, body: Bytes },
    /// 流式：已经读到了第一块数据，剩下的继续从 `rest` 读
    Stream { first: Bytes, rest: ByteStream },
}

/// 一次失败的上游调用。
#[derive(Debug)]
pub enum AttemptError {
    /// 这个渠道不行（网络错误、超时、限流、5xx、key 无效……），换下一个渠道试
    Retryable { reason: String, status: Option<StatusCode>, body: Option<Bytes> },
    /// 请求内容本身有问题（400、413、422），换渠道也没用，直接把上游的错误返回给客户端
    Fatal { status: StatusCode, body: Bytes },
}

impl fmt::Display for AttemptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (reason, body) = match self {
            Self::Retryable { reason, body, .. } => (reason.clone(), body.as_ref()),
            Self::Fatal { status, body } => (format!("上游返回 {status}"), Some(body)),
        };
        f.write_str(&reason)?;
        if let Some(body) = body.filter(|b| !b.is_empty()) {
            let text: String = String::from_utf8_lossy(body).chars().take(300).collect();
            write!(f, ": {text}")?;
        }
        Ok(())
    }
}

/// 调用渠道的 chat completions 接口。`request` 里的模型名应该已经换成了这个渠道的真实模型名。
pub async fn chat_completions(
    client: &reqwest::Client,
    channel: &Channel,
    request: &ChatCompletionRequest,
) -> Result<Upstream, AttemptError> {
    match channel.protocol() {
        Protocol::OpenaiCompat => openai_compat::chat_completions(client, channel, request).await,
    }
}

/// 根据上游返回的错误状态码，决定要不要换渠道。
fn classify(status: StatusCode, body: Bytes) -> AttemptError {
    match status.as_u16() {
        400 | 413 | 422 => AttemptError::Fatal { status, body },
        _ => {
            AttemptError::Retryable { reason: format!("上游返回 {status}"), status: Some(status), body: Some(body) }
        }
    }
}

fn retryable(reason: String) -> AttemptError {
    AttemptError::Retryable { reason, status: None, body: None }
}

/// reqwest 的错误信息里没有底层原因（DNS、TLS、连接被拒……），把整条错误链拼起来方便排查。
fn describe(error: &(dyn StdError + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_request_errors_are_fatal() {
        for code in [400, 413, 422] {
            let status = StatusCode::from_u16(code).unwrap();
            assert!(matches!(classify(status, Bytes::new()), AttemptError::Fatal { .. }));
        }
        for code in [401, 403, 404, 408, 429, 500, 502, 503] {
            let status = StatusCode::from_u16(code).unwrap();
            assert!(matches!(classify(status, Bytes::new()), AttemptError::Retryable { .. }), "{code}");
        }
    }
}

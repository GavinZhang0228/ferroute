//! OpenAI Chat Completions 协议（大多数厂商的"OpenAI 兼容接口"也用它）。
//!
//! 结构体只定义网关需要读或改的字段，其余字段一律放进 `extra` 原样转发，
//! 这样厂商新增的参数不会被网关悄悄丢掉。

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::TokenEstimator;

/// `POST /v1/chat/completions` 的请求体。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatCompletionRequest {
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_options: Option<StreamOptions>,
    /// messages、tools、temperature……以及网关不认识的字段，原样保留
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StreamOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_usage: Option<bool>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl ChatCompletionRequest {
    pub fn is_stream(&self) -> bool {
        self.stream.unwrap_or(false)
    }

    /// 客户端自己是否要了流里的用量（`stream_options.include_usage`）。
    pub fn wants_stream_usage(&self) -> bool {
        self.stream_options.as_ref().and_then(|options| options.include_usage).unwrap_or(false)
    }

    /// 生成发给某个渠道的请求。只改两处，其余原样转发：
    /// - 换成该渠道里的真实模型名；
    /// - 流式请求打开 `include_usage`，否则上游不会在流里返回用量，没法记账。
    ///   客户端自己没要的话，上游因此多发的用量事件不会转给它，见 [`crate::sse`]。
    pub fn for_upstream(&self, upstream_model: &str) -> Self {
        let mut request = self.clone();
        request.model = upstream_model.to_owned();
        if request.is_stream() {
            request.stream_options.get_or_insert_with(StreamOptions::default).include_usage = Some(true);
        }
        request
    }

    /// 估算输入 token 数（只数 messages 里的文本，图片等不算）。上游没返回 usage 时兜底用。
    pub fn estimate_prompt_tokens(&self) -> u64 {
        let mut est = TokenEstimator::default();
        if let Some(Value::Array(messages)) = self.extra.get("messages") {
            for message in messages {
                match message.get("content") {
                    Some(Value::String(text)) => est.feed(text),
                    Some(Value::Array(parts)) => {
                        for part in parts {
                            if let Some(Value::String(text)) = part.get("text") {
                                est.feed(text);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        est.tokens()
    }
}

/// 上游返回的 token 用量。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    #[serde(default, deserialize_with = "null_as_zero")]
    pub prompt_tokens: u64,
    #[serde(default, deserialize_with = "null_as_zero")]
    pub completion_tokens: u64,
}

/// 有的厂商会把字段写成 null，按 0 处理，免得整条 usage 解析失败。
fn null_as_zero<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    Ok(Option::<u64>::deserialize(deserializer)?.unwrap_or(0))
}

/// 消息或增量里可能包含文本的字段。`reasoning_content` 是 DeepSeek 等厂商的思考内容。
#[derive(Debug, Default, Deserialize)]
pub(crate) struct TextParts {
    #[serde(default)]
    content: Option<Value>,
    #[serde(default)]
    reasoning_content: Option<Value>,
}

impl TextParts {
    pub(crate) fn feed_into(&self, est: &mut TokenEstimator) {
        for value in [&self.content, &self.reasoning_content].into_iter().flatten() {
            if let Value::String(text) = value {
                est.feed(text);
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct CompletionBody {
    #[serde(default)]
    usage: Option<Usage>,
    #[serde(default)]
    choices: Option<Vec<CompletionChoice>>,
}

#[derive(Debug, Deserialize)]
struct CompletionChoice {
    #[serde(default)]
    message: Option<TextParts>,
}

/// 解析非流式响应体，返回上游报告的 usage，以及按输出内容估算的输出 token 数
/// （usage 缺失时兜底用）。响应体解析失败时返回 `(None, 0)`。
pub fn inspect_response(body: &[u8]) -> (Option<Usage>, u64) {
    let Ok(parsed) = serde_json::from_slice::<CompletionBody>(body) else {
        return (None, 0);
    };
    let mut est = TokenEstimator::default();
    for choice in parsed.choices.into_iter().flatten() {
        if let Some(message) = choice.message {
            message.feed_into(&mut est);
        }
    }
    (parsed.usage, est.tokens())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn parse(value: Value) -> ChatCompletionRequest {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn for_upstream_rewrites_model_and_keeps_unknown_fields() {
        let request = parse(json!({
            "model": "deepseek/deepseek-chat",
            "stream": true,
            "stream_options": {"some_future_option": 1},
            "messages": [{"role": "user", "content": "hi"}],
            "vendor_param": {"x": 1},
        }));
        let upstream = serde_json::to_value(request.for_upstream("deepseek-chat")).unwrap();
        assert_eq!(
            upstream,
            json!({
                "model": "deepseek-chat",
                "stream": true,
                "stream_options": {"include_usage": true, "some_future_option": 1},
                "messages": [{"role": "user", "content": "hi"}],
                "vendor_param": {"x": 1},
            })
        );
    }

    #[test]
    fn non_stream_request_gets_no_stream_options() {
        let request = parse(json!({"model": "m", "messages": []}));
        let upstream = serde_json::to_value(request.for_upstream("real")).unwrap();
        assert_eq!(upstream, json!({"model": "real", "messages": []}));
    }

    #[test]
    fn knows_whether_the_client_asked_for_stream_usage() {
        let asked = |body: Value| parse(body).wants_stream_usage();
        assert!(!asked(json!({"model": "m", "stream": true})));
        assert!(!asked(json!({"model": "m", "stream": true, "stream_options": {"include_usage": false}})));
        assert!(asked(json!({"model": "m", "stream": true, "stream_options": {"include_usage": true}})));
    }

    #[test]
    fn estimates_prompt_from_text_parts_only() {
        let request = parse(json!({
            "model": "m",
            "messages": [
                {"role": "system", "content": "abcdefgh"},
                {"role": "user", "content": [
                    {"type": "text", "text": "你好"},
                    {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}},
                ]},
            ],
        }));
        assert_eq!(request.estimate_prompt_tokens(), 2 + 2);
    }

    #[test]
    fn inspects_usage_and_falls_back_to_estimate() {
        let with_usage = json!({
            "choices": [{"message": {"role": "assistant", "content": "hello"}}],
            "usage": {"prompt_tokens": 9, "completion_tokens": 1, "total_tokens": 10},
        });
        let (usage, _) = inspect_response(with_usage.to_string().as_bytes());
        assert_eq!(usage, Some(Usage { prompt_tokens: 9, completion_tokens: 1 }));

        let without_usage = json!({"choices": [{"message": {"content": "你好世界", "reasoning_content": "嗯"}}]});
        assert_eq!(inspect_response(without_usage.to_string().as_bytes()), (None, 5));

        assert_eq!(inspect_response(b"not json"), (None, 0));
    }
}

//! 旁路观察 SSE（Server-Sent Events）字节流。
//!
//! 网关把上游的流式响应转发给客户端，同时用这里的观察者从中提取 usage
//! 和已输出的文本量。上游数据块的边界和 SSE 事件的边界不一定对齐，所以要自己按行缓冲。
//!
//! 默认原样转发。只有一种情况会改动转发的内容：客户端没要用量，是网关为了记账替它要的，
//! 这时把上游因此多发的"只含用量"的事件去掉，让客户端收到的和直接调用厂商时一样。
//!
//! 限制：只处理单行的 `data:` 事件。OpenAI 兼容接口都是一行一个 JSON，够用了。

use bytes::Bytes;
use serde::Deserialize;

use crate::TokenEstimator;
use crate::openai::{TextParts, Usage};

#[derive(Debug, Default)]
pub struct SseUsageObserver {
    /// 还没凑成完整一行的字节
    pending: Vec<u8>,
    state: Observed,
    /// 是否把只含用量的事件从转发的数据里去掉
    hide_usage_event: bool,
    /// 正在去掉一个事件：它后面的行一直丢到事件结尾的空行为止
    skipping: bool,
}

#[derive(Debug, Default)]
struct Observed {
    usage: Option<Usage>,
    output: TokenEstimator,
    done: bool,
}

/// 一行 SSE 数据是什么
#[derive(Debug, PartialEq, Eq)]
enum Line {
    /// 空行：一个事件到此结束
    Blank,
    /// 只含用量、没有任何输出内容的 `data:` 行
    UsageOnly,
    Other,
}

impl SseUsageObserver {
    /// `hide_usage_event`：客户端自己没要用量时传 true，见模块说明。
    pub fn new(hide_usage_event: bool) -> Self {
        Self { hide_usage_event, ..Self::default() }
    }

    /// 喂入一块上游数据，返回要转发给客户端的部分。
    ///
    /// 不隐藏用量事件时原样返回这块数据。隐藏时只返回已经凑成整行的部分（没凑完的留到下次），
    /// 并去掉只含用量的事件，所以返回值可能是空的。
    pub fn feed(&mut self, chunk: Bytes) -> Bytes {
        self.pending.extend_from_slice(&chunk);
        let mut forward = Vec::new();
        let mut start = 0;
        while let Some(offset) = self.pending[start..].iter().position(|&b| b == b'\n') {
            let end = start + offset + 1; // 包括换行符
            let line = &self.pending[start..end];
            let kind = self.state.handle_line(line);
            if self.hide_usage_event {
                let drop_line = if self.skipping {
                    self.skipping = kind != Line::Blank;
                    true
                } else {
                    self.skipping = kind == Line::UsageOnly;
                    self.skipping
                };
                if !drop_line {
                    forward.extend_from_slice(line);
                }
            }
            start = end;
        }
        self.pending.drain(..start);
        if self.hide_usage_event { Bytes::from(forward) } else { chunk }
    }

    /// 上游结束时调用，处理最后一行没有换行符的情况；返回还要转发给客户端的数据。
    pub fn finish(&mut self) -> Bytes {
        let rest = std::mem::take(&mut self.pending);
        if rest.is_empty() {
            return Bytes::new();
        }
        let kind = self.state.handle_line(&rest);
        // 原样转发时这些字节早就发出去了
        if self.hide_usage_event && !self.skipping && kind != Line::UsageOnly {
            Bytes::from(rest)
        } else {
            Bytes::new()
        }
    }

    /// 上游在流里报告的用量（OpenAI 协议在最后一个事件里给出）。
    pub fn usage(&self) -> Option<Usage> {
        self.state.usage
    }

    /// 按已输出的文本估算的输出 token 数。
    pub fn completion_estimate(&self) -> u64 {
        self.state.output.tokens()
    }

    /// 是否已经收到 `data: [DONE]`。
    pub fn saw_done(&self) -> bool {
        self.state.done
    }
}

impl Observed {
    fn handle_line(&mut self, line: &[u8]) -> Line {
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() {
            return Line::Blank;
        }
        // 注释行（": keep-alive"）、event:、id: 等都跳过
        let Some(data) = line.strip_prefix(b"data:") else {
            return Line::Other;
        };
        let data = data.trim_ascii();
        if data == b"[DONE]" {
            self.done = true;
            return Line::Other;
        }
        let Ok(chunk) = serde_json::from_slice::<StreamChunk>(data) else {
            return Line::Other;
        };
        let choices = chunk.choices.unwrap_or_default();
        let usage_only = chunk.usage.is_some() && choices.is_empty();
        if let Some(usage) = chunk.usage {
            self.usage = Some(usage);
        }
        for choice in choices {
            if let Some(delta) = choice.delta {
                delta.feed_into(&mut self.output);
            }
        }
        if usage_only { Line::UsageOnly } else { Line::Other }
    }
}

#[derive(Deserialize)]
struct StreamChunk {
    #[serde(default)]
    choices: Option<Vec<StreamChoice>>,
    #[serde(default)]
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct StreamChoice {
    #[serde(default)]
    delta: Option<TextParts>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const USAGE_EVENT: &str =
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":7,\"total_tokens\":19}}\n\n";
    const STREAM: &str = concat!(
        ": keep-alive\n\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"\"}}]}\n\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"你好\"}}]}\r\n\r\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hello\"}}],\"usage\":null}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":7,\"total_tokens\":19}}\n\n",
        "data: [DONE]\n\n",
    );

    /// 把数据从 `split` 处切成两块喂进去，返回转发给客户端的全部数据。
    fn run(observer: &mut SseUsageObserver, data: &str, split: usize) -> Vec<u8> {
        let bytes = data.as_bytes();
        let mut forwarded = observer.feed(Bytes::copy_from_slice(&bytes[..split])).to_vec();
        forwarded.extend_from_slice(&observer.feed(Bytes::copy_from_slice(&bytes[split..])));
        forwarded.extend_from_slice(&observer.finish());
        forwarded
    }

    #[test]
    fn passes_through_and_extracts_usage_wherever_the_chunks_split() {
        for split in 0..=STREAM.len() {
            let mut observer = SseUsageObserver::new(false);
            assert_eq!(run(&mut observer, STREAM, split), STREAM.as_bytes(), "split at {split}");
            assert_eq!(observer.usage(), Some(Usage { prompt_tokens: 12, completion_tokens: 7 }), "split at {split}");
            assert!(observer.saw_done());
            // "你好" → 2，"hello" → 2
            assert_eq!(observer.completion_estimate(), 4);
        }
    }

    #[test]
    fn hides_the_usage_only_event_wherever_the_chunks_split() {
        let expected = STREAM.replace(USAGE_EVENT, "");
        assert_ne!(expected, STREAM);
        for split in 0..=STREAM.len() {
            let mut observer = SseUsageObserver::new(true);
            assert_eq!(run(&mut observer, STREAM, split), expected.as_bytes(), "split at {split}");
            assert_eq!(observer.usage(), Some(Usage { prompt_tokens: 12, completion_tokens: 7 }), "split at {split}");
            assert!(observer.saw_done());
        }
    }

    #[test]
    fn keeps_usage_that_comes_with_content() {
        // 有的厂商把用量放在最后一个带内容的事件里，这种事件不能去掉
        let stream = "data: {\"choices\":[{\"delta\":{\"content\":\"好\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":1}}\n\ndata: [DONE]\n\n";
        let mut observer = SseUsageObserver::new(true);
        assert_eq!(run(&mut observer, stream, 10), stream.as_bytes());
        assert_eq!(observer.usage(), Some(Usage { prompt_tokens: 3, completion_tokens: 1 }));
    }

    #[test]
    fn forwards_a_last_line_without_newline() {
        let stream = "data: {\"choices\":[{\"delta\":{\"content\":\"好\"}}]}\n\ndata: [DONE]";
        let mut observer = SseUsageObserver::new(true);
        assert_eq!(run(&mut observer, stream, 5), stream.as_bytes());
        assert!(observer.saw_done());
    }

    #[test]
    fn byte_by_byte_feeding_works() {
        let mut observer = SseUsageObserver::new(true);
        let mut forwarded = Vec::new();
        for byte in STREAM.as_bytes() {
            forwarded.extend_from_slice(&observer.feed(Bytes::copy_from_slice(std::slice::from_ref(byte))));
        }
        forwarded.extend_from_slice(&observer.finish());
        assert_eq!(forwarded, STREAM.replace(USAGE_EVENT, "").as_bytes());
        assert_eq!(observer.usage().map(|u| u.completion_tokens), Some(7));
    }

    #[test]
    fn without_usage_only_estimates() {
        let mut observer = SseUsageObserver::new(false);
        observer.feed(Bytes::from_static(
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"想一想\",\"content\":null}}]}\n\n".as_bytes(),
        ));
        assert_eq!(observer.usage(), None);
        assert_eq!(observer.completion_estimate(), 3);
        assert!(!observer.saw_done());
    }
}

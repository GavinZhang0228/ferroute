//! 计费：价格、用量记录，以及"不管请求怎么结束都要记一笔"的结算机制。

mod metered;

pub use metered::MeteredStream;

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use protocol::Usage;
use serde::{Deserialize, Serialize};

/// 模型单价：每百万 token 的价格（币种自定，比如人民币元）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Price {
    pub input_per_mtok: f64,
    pub output_per_mtok: f64,
}

impl Price {
    pub fn cost(&self, prompt_tokens: u64, completion_tokens: u64) -> f64 {
        (prompt_tokens as f64 * self.input_per_mtok + completion_tokens as f64 * self.output_per_mtok) / 1_000_000.0
    }
}

/// 一次请求的结局。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// 正常完成
    Ok,
    /// 上游出错、超时，或者所有渠道都失败了
    UpstreamError,
    /// 客户端在完成之前断开了
    ClientDisconnected,
}

impl Outcome {
    /// 和序列化成 JSON 时一样的写法，存数据库时用。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::UpstreamError => "upstream_error",
            Self::ClientDisconnected => "client_disconnected",
        }
    }
}

/// 一条用量记录，对应一次 API 调用。
#[derive(Debug, Clone, Serialize)]
pub struct UsageRecord {
    pub ts: String,
    pub request_id: String,
    /// 调用方的账号和令牌编号。导入的旧日志里可能没有
    pub user_id: Option<i64>,
    pub token_id: Option<i64>,
    /// 令牌名和账号的用户名，记下当时的名字，以后改名或删掉也能看出是谁
    pub token: String,
    pub owner: String,
    pub team: Option<String>,
    pub model: String,
    pub channel: Option<String>,
    pub stream: bool,
    pub outcome: Outcome,
    pub http_status: u16,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    /// true 表示上游没有返回用量，token 数是估算的
    pub estimated: bool,
    pub cost: f64,
    /// 一共尝试了几个渠道
    pub attempts: u32,
    pub latency_ms: u64,
    /// 流式请求的首字延迟
    pub ttft_ms: Option<u64>,
    pub error: Option<String>,
}

impl UsageRecord {
    /// 请求开始时创建，结果相关的字段先留空，结算时再填。
    pub fn new(
        request_id: String,
        token: String,
        owner: String,
        team: Option<String>,
        model: String,
        stream: bool,
    ) -> Self {
        Self {
            ts: humantime::format_rfc3339_millis(SystemTime::now()).to_string(),
            request_id,
            user_id: None,
            token_id: None,
            token,
            owner,
            team,
            model,
            channel: None,
            stream,
            outcome: Outcome::Ok,
            http_status: 0,
            prompt_tokens: 0,
            completion_tokens: 0,
            estimated: false,
            cost: 0.0,
            attempts: 0,
            latency_ms: 0,
            ttft_ms: None,
            error: None,
        }
    }
}

/// 用量记录的去处（写文件、写数据库……）。
///
/// `record` 必须立即返回、不能阻塞：它会在 `Drop` 里被调用，没法 await。
/// 实现一般是把记录丢进 channel，由后台任务批量落盘。
pub trait UsageSink: Send + Sync {
    fn record(&self, record: UsageRecord);
}

/// 结算时用的 token 数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tokens {
    /// 上游报告的准确用量
    Reported(Usage),
    /// 上游没有报告，按已知内容估算
    Estimated { prompt: u64, completion: u64 },
    /// 没有产生消耗，比如请求没有被任何上游处理
    Zero,
}

/// 一张结算单：请求开始时创建，结束时写成一条用量记录。
///
/// 正常路径上调用 [`Ticket::finish`]。如果处理请求的 future 被中途丢弃
/// （客户端断开时 axum 会这么做），`Drop` 会兜底记一笔，保证每个请求恰好记录一次。
pub struct Ticket {
    sink: Arc<dyn UsageSink>,
    price: Option<Price>,
    started: Instant,
    prompt_estimate: u64,
    record: Option<UsageRecord>,
}

impl Ticket {
    pub fn new(sink: Arc<dyn UsageSink>, price: Option<Price>, prompt_estimate: u64, record: UsageRecord) -> Self {
        Self { sink, price, started: Instant::now(), prompt_estimate, record: Some(record) }
    }

    /// 修改还没写出去的记录，比如填上渠道和尝试次数。
    pub fn record_mut(&mut self) -> &mut UsageRecord {
        self.record.as_mut().expect("记录只会在 finish 或 drop 时被取走")
    }

    pub fn prompt_estimate(&self) -> u64 {
        self.prompt_estimate
    }

    pub fn elapsed_ms(&self) -> u64 {
        millis(self.started.elapsed())
    }

    pub fn finish(mut self, outcome: Outcome, tokens: Tokens, error: Option<String>) {
        self.write(outcome, tokens, error);
    }

    fn write(&mut self, outcome: Outcome, tokens: Tokens, error: Option<String>) {
        let Some(mut record) = self.record.take() else {
            return;
        };
        let (prompt, completion, estimated) = match tokens {
            Tokens::Reported(usage) => (usage.prompt_tokens, usage.completion_tokens, false),
            Tokens::Estimated { prompt, completion } => (prompt, completion, true),
            Tokens::Zero => (0, 0, false),
        };
        record.outcome = outcome;
        record.prompt_tokens = prompt;
        record.completion_tokens = completion;
        record.estimated = estimated;
        record.cost = self.price.map_or(0.0, |price| price.cost(prompt, completion));
        record.latency_ms = self.elapsed_ms();
        if error.is_some() {
            record.error = error;
        }
        self.sink.record(record);
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        // 没走到 finish 就被丢弃了：请求在处理中途被取消，通常是客户端断开。
        // 上游可能已经处理了输入，按估算值记一笔。
        let tokens = Tokens::Estimated { prompt: self.prompt_estimate, completion: 0 };
        self.write(Outcome::ClientDisconnected, tokens, None);
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    pub struct MemorySink(Mutex<Vec<UsageRecord>>);

    impl UsageSink for MemorySink {
        fn record(&self, record: UsageRecord) {
            self.0.lock().unwrap().push(record);
        }
    }

    impl MemorySink {
        pub fn records(&self) -> Vec<UsageRecord> {
            self.0.lock().unwrap().clone()
        }
    }

    pub fn ticket(sink: &Arc<MemorySink>) -> Ticket {
        let record = UsageRecord::new("req-1".into(), "t".into(), "alice".into(), None, "m".into(), true);
        let price = Price { input_per_mtok: 1.0, output_per_mtok: 2.0 };
        Ticket::new(sink.clone(), Some(price), 100, record)
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;

    #[test]
    fn finish_writes_exactly_one_record() {
        let sink = Arc::new(MemorySink::default());
        let mut ticket = ticket(&sink);
        ticket.record_mut().channel = Some("a".into());
        let usage = Usage { prompt_tokens: 1000, completion_tokens: 500 };
        ticket.finish(Outcome::Ok, Tokens::Reported(usage), None);

        let records = sink.records();
        assert_eq!(records.len(), 1, "finish 之后 Drop 不能再记一次");
        let record = &records[0];
        assert_eq!(record.channel.as_deref(), Some("a"));
        assert_eq!((record.prompt_tokens, record.completion_tokens, record.estimated), (1000, 500, false));
        assert!((record.cost - 0.002).abs() < 1e-12);
    }

    #[test]
    fn dropping_an_unfinished_ticket_records_a_disconnect() {
        let sink = Arc::new(MemorySink::default());
        drop(ticket(&sink));
        let records = sink.records();
        assert_eq!(records[0].outcome, Outcome::ClientDisconnected);
        assert!(records[0].estimated);
        assert_eq!(records[0].prompt_tokens, 100);
    }
}

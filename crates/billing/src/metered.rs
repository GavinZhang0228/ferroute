use std::future::Future;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use futures_util::Stream;
use protocol::sse::SseUsageObserver;
use tokio::time::{Instant, Sleep};

use crate::{Outcome, Ticket, Tokens};

/// 包在上游流式响应外面：数据转发给客户端，同时旁路解析出 usage，并在结束时结算。
/// 转发的数据和上游一致，只有客户端没要用量时，去掉网关替它要来的那个用量事件。
///
/// 三种结束方式：
/// - 上游正常结束 → 记 `ok`
/// - 上游出错，或者太久没有新数据 → 给客户端补发一个 SSE 错误事件，记 `upstream_error`
/// - 客户端中途断开 → axum 丢弃这个流，`Drop` 里记 `client_disconnected`
///
/// 客户端断开时，丢弃这个流会顺带断开到上游的连接（Rust 里 drop 就是取消），
/// 所以记账必须放在 `Drop` 里，不能写在"流结束之后"——那段代码根本不会执行。
pub struct MeteredStream<S> {
    first: Option<Bytes>,
    inner: S,
    observer: SseUsageObserver,
    idle_timeout: Duration,
    idle: Pin<Box<Sleep>>,
    ticket: Option<Ticket>,
    done: bool,
}

impl<S> MeteredStream<S>
where
    S: Stream<Item = io::Result<Bytes>> + Unpin,
{
    /// `first` 是已经从上游读到的第一块数据：网关读到它，才确认上游真的开始输出了，
    /// 在那之前失败都还能换渠道重试。`client_wants_usage`：客户端自己是否要了流里的用量。
    pub fn new(first: Bytes, inner: S, idle_timeout: Duration, ticket: Ticket, client_wants_usage: bool) -> Self {
        Self {
            first: Some(first),
            inner,
            observer: SseUsageObserver::new(!client_wants_usage),
            idle_timeout,
            idle: Box::pin(tokio::time::sleep(idle_timeout)),
            ticket: Some(ticket),
            done: false,
        }
    }
}

impl<S> MeteredStream<S> {
    fn settle(&mut self, outcome: Outcome, error: Option<String>) {
        if let Some(ticket) = self.ticket.take() {
            let tokens = match self.observer.usage() {
                Some(usage) => Tokens::Reported(usage),
                None => Tokens::Estimated {
                    prompt: ticket.prompt_estimate(),
                    completion: self.observer.completion_estimate(),
                },
            };
            ticket.finish(outcome, tokens, error);
        }
    }

    /// 上游中途出错：先结算，再给客户端发一个 OpenAI 格式的 SSE 错误事件，然后结束。
    fn fail(&mut self, message: String) -> Poll<Option<io::Result<Bytes>>> {
        self.done = true;
        let event = serde_json::json!({"error": {"message": message, "type": "upstream_error"}});
        self.settle(Outcome::UpstreamError, Some(message));
        Poll::Ready(Some(Ok(Bytes::from(format!("data: {event}\n\n")))))
    }
}

impl<S> Stream for MeteredStream<S>
where
    S: Stream<Item = io::Result<Bytes>> + Unpin,
{
    type Item = io::Result<Bytes>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = &mut *self;
        loop {
            if this.done {
                return Poll::Ready(None);
            }
            let chunk = match this.first.take() {
                Some(first) => first,
                None => match Pin::new(&mut this.inner).poll_next(cx) {
                    Poll::Ready(Some(Ok(chunk))) => chunk,
                    Poll::Ready(Some(Err(error))) => return this.fail(format!("读取上游响应出错: {error}")),
                    Poll::Ready(None) => {
                        this.done = true;
                        let rest = this.observer.finish();
                        this.settle(Outcome::Ok, None);
                        return Poll::Ready((!rest.is_empty()).then_some(Ok(rest)));
                    }
                    Poll::Pending => {
                        if this.idle.as_mut().poll(cx).is_ready() {
                            let secs = this.idle_timeout.as_secs();
                            return this.fail(format!("上游超过 {secs} 秒没有输出新数据"));
                        }
                        return Poll::Pending;
                    }
                },
            };
            this.idle.as_mut().reset(Instant::now() + this.idle_timeout);
            let forward = this.observer.feed(chunk);
            // 空的数据块不发给客户端，接着读下一块：可能是半行还没凑完，或者整块都是被去掉的用量事件
            if !forward.is_empty() {
                return Poll::Ready(Some(Ok(forward)));
            }
        }
    }
}

impl<S> Drop for MeteredStream<S> {
    fn drop(&mut self) {
        // 走到这里还没结算，说明客户端中途断开了
        self.settle(Outcome::ClientDisconnected, None);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use futures_util::{StreamExt, stream};

    use super::*;
    use crate::test_support::{MemorySink, ticket};

    fn bytes(text: &str) -> Bytes {
        Bytes::copy_from_slice(text.as_bytes())
    }

    const CONTENT: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"你好世界\"}}]}\n\n";
    const USAGE: &str = "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":20}}\n\n";

    #[tokio::test]
    async fn completes_with_reported_usage() {
        let sink = Arc::new(MemorySink::default());
        let rest = stream::iter([Ok(bytes(USAGE)), Ok(bytes("data: [DONE]\n\n"))]);
        let metered = MeteredStream::new(bytes(CONTENT), rest, Duration::from_secs(5), ticket(&sink), true);

        let chunks: Vec<io::Result<Bytes>> = metered.collect().await;
        assert_eq!(chunks.len(), 3, "数据要原样转发");

        let record = &sink.records()[0];
        assert_eq!(record.outcome, Outcome::Ok);
        assert_eq!((record.prompt_tokens, record.completion_tokens, record.estimated), (10, 20, false));
        assert!((record.cost - 50.0 / 1e6).abs() < 1e-12);
    }

    #[tokio::test]
    async fn hides_the_usage_event_the_client_did_not_ask_for() {
        let sink = Arc::new(MemorySink::default());
        let rest = stream::iter([Ok(bytes(USAGE)), Ok(bytes("data: [DONE]\n\n"))]);
        let metered = MeteredStream::new(bytes(CONTENT), rest, Duration::from_secs(5), ticket(&sink), false);

        let chunks: Vec<Bytes> = metered.map(Result::unwrap).collect().await;
        assert_eq!(chunks, [bytes(CONTENT), bytes("data: [DONE]\n\n")], "用量事件不转发，也不发空数据块");

        let record = &sink.records()[0];
        assert_eq!((record.prompt_tokens, record.completion_tokens, record.estimated), (10, 20, false));
    }

    #[tokio::test]
    async fn client_disconnect_is_recorded_on_drop() {
        let sink = Arc::new(MemorySink::default());
        let rest = stream::pending::<io::Result<Bytes>>();
        let mut metered = MeteredStream::new(bytes(CONTENT), rest, Duration::from_secs(5), ticket(&sink), true);

        assert!(metered.next().await.is_some(), "客户端收到了第一块");
        drop(metered); // 然后断开

        let records = sink.records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].outcome, Outcome::ClientDisconnected);
        // 上游没来得及报告用量：输入用请求里的估算，输出按已经转发的"你好世界"估算
        assert!(records[0].estimated);
        assert_eq!((records[0].prompt_tokens, records[0].completion_tokens), (100, 4));
    }

    #[tokio::test]
    async fn upstream_error_mid_stream_becomes_an_sse_error_event() {
        let sink = Arc::new(MemorySink::default());
        let rest = stream::iter([Err(io::Error::other("connection reset"))]);
        let mut metered = MeteredStream::new(bytes(CONTENT), rest, Duration::from_secs(5), ticket(&sink), true);

        metered.next().await.unwrap().unwrap();
        let event = metered.next().await.unwrap().unwrap();
        assert!(String::from_utf8_lossy(&event).contains("connection reset"));
        assert!(metered.next().await.is_none());

        let record = &sink.records()[0];
        assert_eq!(record.outcome, Outcome::UpstreamError);
        assert!(record.error.as_deref().unwrap().contains("connection reset"));
    }

    #[tokio::test(start_paused = true)]
    async fn idle_timeout_ends_the_stream() {
        let sink = Arc::new(MemorySink::default());
        let rest = stream::pending::<io::Result<Bytes>>();
        let mut metered = MeteredStream::new(bytes(CONTENT), rest, Duration::from_secs(30), ticket(&sink), true);

        metered.next().await.unwrap().unwrap();
        // 时间是暂停的，运行时空闲时会直接快进到下一个定时器
        let event = metered.next().await.unwrap().unwrap();
        assert!(String::from_utf8_lossy(&event).contains("30 秒"));
        assert!(metered.next().await.is_none());
        assert_eq!(sink.records()[0].outcome, Outcome::UpstreamError);
    }
}

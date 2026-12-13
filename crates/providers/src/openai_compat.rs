//! OpenAI 兼容协议的适配器。

use futures_util::{StreamExt, TryStreamExt};
use reqwest::header::CONTENT_TYPE;

use super::*;

pub(crate) async fn chat_completions(
    client: &reqwest::Client,
    channel: &Channel,
    request: &ChatCompletionRequest,
) -> Result<Upstream, AttemptError> {
    let url = format!("{}/chat/completions", channel.base_url());
    let body = serde_json::to_vec(request).map_err(|e| retryable(format!("序列化请求失败: {e}")))?;
    let stream = request.is_stream();
    let timeout = channel.response_timeout();

    let call = async {
        let response = client
            .post(&url)
            .bearer_auth(channel.next_key())
            .header(CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await
            .map_err(|e| retryable(format!("请求上游失败: {}", describe(&e))))?;

        let status = response.status();
        if !status.is_success() {
            let body = response.bytes().await.unwrap_or_default();
            return Err(classify(status, body));
        }

        if stream {
            // 先读到第一块数据再返回：在这之前出错，还能换渠道重试；
            // 一旦开始给客户端发数据，就只能把错误告诉客户端了。
            let mut rest: ByteStream = Box::pin(response.bytes_stream().map_err(io::Error::other));
            match rest.next().await {
                Some(Ok(first)) => Ok(Upstream::Stream { first, rest }),
                Some(Err(e)) => Err(retryable(format!("读取上游响应失败: {}", describe(&e)))),
                None => Err(retryable("上游的流式响应是空的".to_owned())),
            }
        } else {
            let content_type = response.headers().get(CONTENT_TYPE).cloned();
            let body = response.bytes().await.map_err(|e| retryable(format!("读取上游响应失败: {}", describe(&e))))?;
            Ok(Upstream::Complete { status, content_type, body })
        }
    };

    // 这里只限制"等到响应开始"的时间；流式输出过程中的空闲超时由 billing::MeteredStream 负责。
    // 不能给整个请求设总超时，否则长输出会被砍断。
    match tokio::time::timeout(timeout, call).await {
        Ok(result) => result,
        Err(_) => Err(retryable(format!("上游 {} 秒内没有响应", timeout.as_secs()))),
    }
}

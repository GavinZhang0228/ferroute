//! 端到端测试（数据面 /v1）：真实启动网关，用 wiremock 模拟上游。

mod common;

use billing::Outcome;
use common::{TestGateway, channel, json_body};
use serde_json::{Value, json};
use wiremock::matchers::{body_partial_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn completion(content: &str, prompt_tokens: u64, completion_tokens: u64) -> Value {
    json!({
        "id": "chatcmpl-1",
        "object": "chat.completion",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": content}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": prompt_tokens, "completion_tokens": completion_tokens},
    })
}

fn hello(stream: bool) -> Value {
    json!({"model": "test/chat", "stream": stream, "messages": [{"role": "user", "content": "hello"}]})
}

#[tokio::test]
async fn rejects_missing_or_wrong_key() {
    let upstream = MockServer::start().await;
    let gw = TestGateway::start(vec![channel("a", &upstream, 0)]).await;
    let url = gw.url("/v1/models");

    let response = gw.client.get(&url).send().await.unwrap();
    assert_eq!(response.status(), 401);
    assert_eq!(json_body(response).await["error"]["code"], "invalid_api_key");

    let response = gw.client.get(&url).bearer_auth("sk-wrong").send().await.unwrap();
    assert_eq!(response.status(), 401);

    // Anthropic SDK 的写法也要认
    let response = gw.client.get(&url).header("x-api-key", &gw.key).send().await.unwrap();
    assert_eq!(response.status(), 200);
}

#[tokio::test]
async fn lists_only_models_the_token_can_use() {
    let upstream = MockServer::start().await;
    let gw = TestGateway::start(vec![channel("a", &upstream, 0)]).await;
    let response = gw.client.get(format!("{}/v1/models", gw.base)).bearer_auth(&gw.key).send().await.unwrap();
    let body = json_body(response).await;
    let ids: Vec<&str> = body["data"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["test/chat"], "test/other 存在，但这个令牌无权使用");
    assert_eq!(body["data"][0]["owned_by"], "test");
}

#[tokio::test]
async fn forbids_models_outside_the_token_scope() {
    let upstream = MockServer::start().await;
    let gw = TestGateway::start(vec![channel("a", &upstream, 0)]).await;
    let response = gw.chat(json!({"model": "test/other", "messages": []})).await;
    assert_eq!(response.status(), 403);
    assert_eq!(json_body(response).await["error"]["code"], "model_not_allowed");
    assert!(gw.records().is_empty(), "被拒绝的请求不产生用量");
}

#[tokio::test]
async fn passes_through_non_stream_responses_and_records_usage() {
    let upstream = MockServer::start().await;
    let reply = completion("hi", 11, 3);
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", "Bearer upstream-key-a"))
        // 模型名换成了渠道里的真实名字，网关不认识的参数原样带过去
        .and(body_partial_json(json!({"model": "real-model-a", "vendor_param": 42})))
        .respond_with(ResponseTemplate::new(200).set_body_json(&reply))
        .expect(1)
        .mount(&upstream)
        .await;
    let gw = TestGateway::start(vec![channel("a", &upstream, 0)]).await;

    let mut body = hello(false);
    body["vendor_param"] = json!(42);
    let response = gw.chat(body).await;
    assert_eq!(response.status(), 200);
    assert!(response.headers().contains_key("x-request-id"));
    assert_eq!(json_body(response).await, reply);

    let records = gw.records();
    assert_eq!(records.len(), 1);
    let record = &records[0];
    assert_eq!(record.outcome, Outcome::Ok);
    assert_eq!(record.channel.as_deref(), Some("a"));
    assert_eq!((record.owner.as_str(), record.team.as_deref()), ("alice", Some("platform")));
    assert_eq!((record.prompt_tokens, record.completion_tokens, record.estimated), (11, 3, false));
    assert!((record.cost - (11.0 * 1.0 + 3.0 * 2.0) / 1e6).abs() < 1e-12);
}

#[tokio::test]
async fn streams_through_and_records_usage() {
    let upstream = MockServer::start().await;
    let content = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"你好\"}}]}\n\n";
    let usage = "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":2}}\n\n";
    let done = "data: [DONE]\n\n";
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        // 不管客户端要没要，网关都向上游要用量，好记账
        .and(body_partial_json(json!({"stream": true, "stream_options": {"include_usage": true}})))
        .respond_with(ResponseTemplate::new(200).set_body_raw(format!("{content}{usage}{done}"), "text/event-stream"))
        .expect(2)
        .mount(&upstream)
        .await;
    let gw = TestGateway::start(vec![channel("a", &upstream, 0)]).await;

    // 客户端没要用量：收到的和直接调用厂商时一样，没有网关替它要来的用量事件
    let response = gw.chat(hello(true)).await;
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    assert_eq!(response.bytes().await.unwrap(), format!("{content}{done}").as_bytes());

    // 客户端自己要了用量：原样转发
    let mut body = hello(true);
    body["stream_options"] = json!({"include_usage": true});
    let response = gw.chat(body).await;
    assert_eq!(response.bytes().await.unwrap(), format!("{content}{usage}{done}").as_bytes());

    let records = gw.records();
    assert_eq!(records.len(), 2);
    for record in records {
        assert_eq!(record.outcome, Outcome::Ok);
        assert!(record.stream);
        assert_eq!((record.prompt_tokens, record.completion_tokens, record.estimated), (5, 2, false));
        assert!(record.ttft_ms.is_some());
    }
}

#[tokio::test]
async fn fails_over_to_the_next_channel() {
    let broken = MockServer::start().await;
    Mock::given(method("POST")).respond_with(ResponseTemplate::new(503)).expect(1).mount(&broken).await;
    let healthy = MockServer::start().await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({"model": "real-model-backup"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(completion("ok", 1, 1)))
        .expect(1)
        .mount(&healthy)
        .await;
    let gw = TestGateway::start(vec![channel("primary", &broken, 10), channel("backup", &healthy, 0)]).await;

    let response = gw.chat(hello(false)).await;
    assert_eq!(response.status(), 200);
    let record = &gw.records()[0];
    assert_eq!(record.attempts, 2);
    assert_eq!(record.channel.as_deref(), Some("backup"));
    assert_eq!(record.outcome, Outcome::Ok);
}

#[tokio::test]
async fn does_not_retry_bad_requests() {
    let first = MockServer::start().await;
    let upstream_error = json!({"error": {"message": "messages 不能为空", "type": "invalid_request_error"}});
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(400).set_body_json(&upstream_error))
        .expect(1)
        .mount(&first)
        .await;
    let second = MockServer::start().await;
    Mock::given(method("POST")).respond_with(ResponseTemplate::new(200)).expect(0).mount(&second).await;
    let gw = TestGateway::start(vec![channel("first", &first, 10), channel("second", &second, 0)]).await;

    let response = gw.chat(hello(false)).await;
    assert_eq!(response.status(), 400);
    assert_eq!(json_body(response).await, upstream_error, "上游的错误要原样返回");
    let record = &gw.records()[0];
    assert_eq!((record.outcome, record.attempts, record.http_status), (Outcome::UpstreamError, 1, 400));
}

#[tokio::test]
async fn returns_the_last_upstream_error_when_every_channel_fails() {
    let upstream = MockServer::start().await;
    let rate_limited = json!({"error": {"message": "rate limit", "type": "rate_limit_error"}});
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(429).set_body_json(&rate_limited))
        .mount(&upstream)
        .await;
    let gw = TestGateway::start(vec![channel("only", &upstream, 0)]).await;

    let response = gw.chat(hello(false)).await;
    assert_eq!(response.status(), 429, "客户端需要看到 429 才知道要退避");
    assert_eq!(json_body(response).await, rate_limited);
    let record = &gw.records()[0];
    assert_eq!((record.outcome, record.prompt_tokens), (Outcome::UpstreamError, 0));
    assert!(record.error.as_deref().unwrap().contains("429"));
}

#[tokio::test]
async fn allows_browser_clients_via_cors() {
    let upstream = MockServer::start().await;
    let gw = TestGateway::start(vec![channel("a", &upstream, 0)]).await;
    let origin = "https://chat.example.com";

    // 浏览器先发预检请求，这时还不带令牌
    let response = gw
        .client
        .request(reqwest::Method::OPTIONS, format!("{}/v1/chat/completions", gw.base))
        .header("origin", origin)
        .header("access-control-request-method", "POST")
        .header("access-control-request-headers", "authorization,content-type")
        .send()
        .await
        .unwrap();
    assert!(response.status().is_success(), "预检请求不需要令牌：{}", response.status());
    assert_eq!(response.headers()["access-control-allow-origin"], "*");
    // Authorization 不在 "*" 的范围内，必须明确列出来，否则浏览器不会发带令牌的请求
    let allowed = response.headers()["access-control-allow-headers"].to_str().unwrap().to_ascii_lowercase();
    assert!(allowed.contains("authorization"), "{allowed}");

    // 正式请求的响应也要带 CORS 头，网页才能读到结果
    let response = gw
        .client
        .get(format!("{}/v1/models", gw.base))
        .bearer_auth(&gw.key)
        .header("origin", origin)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["access-control-allow-origin"], "*");
}

#[tokio::test]
async fn rejects_oversized_bodies_with_an_openai_style_error() {
    let upstream = MockServer::start().await;
    let gw = TestGateway::start(vec![channel("a", &upstream, 0)]).await;
    // 测试网关的上限是 1MB，请求体正好多 1 个字节：网关读到最后一个字节才超限，整个请求体都读完了，结果不受时序影响。
    // 超出很多时，网关回 413 后就关闭连接，客户端可能还在上传，拿到的是连接重置而不是 413。
    let request = |content: &str| json!({"model": "test/chat", "messages": [{"role": "user", "content": content}]});
    let padding = 1024 * 1024 + 1 - request("").to_string().len();
    let response = gw.chat(request(&"x".repeat(padding))).await;
    assert_eq!(response.status(), 413);
    assert_eq!(json_body(response).await["error"]["type"], "invalid_request_error");
}

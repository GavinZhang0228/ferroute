//! 模拟一个 OpenAI 兼容的上游，没有真实 API key 也能试网关。
//!
//! 运行：cargo run -p ferroute --example mock_upstream
//! - GET  /v1/models                 列出模型 echo，网页上「测试连接」用
//! - POST /v1/chat/completions        正常响应，回显最后一条用户消息，支持流式
//! - POST /flaky/v1/chat/completions  永远返回 503，用来演示故障切换

use std::convert::Infallible;
use std::time::Duration;

use axum::body::Body;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::{StreamExt, stream};
use serde_json::{Value, json};

#[tokio::main]
async fn main() {
    let app = Router::new()
        .route(
            "/v1/models",
            get(|| async { Json(json!({"object": "list", "data": [{"id": "echo", "object": "model"}]})) }),
        )
        .route("/v1/chat/completions", post(chat))
        .route(
            "/flaky/v1/chat/completions",
            post(|| async {
                let error = json!({"error": {"message": "mock: 这个渠道暂时不可用", "type": "server_error"}});
                (StatusCode::SERVICE_UNAVAILABLE, Json(error))
            }),
        );
    let listener =
        tokio::net::TcpListener::bind("127.0.0.1:9000").await.expect("监听 127.0.0.1:9000 失败，端口被占用了？");
    println!("模拟上游已启动：http://127.0.0.1:9000/v1");
    axum::serve(listener, app).await.unwrap();
}

async fn chat(Json(request): Json<Value>) -> Response {
    let model = request["model"].as_str().unwrap_or("mock").to_owned();
    let prompt = last_user_message(&request);
    let reply = format!("你好！这是模拟上游的回复。你刚才说：{prompt}");
    // 每 4 个字一块，假装每块是一个 token
    let chars: Vec<char> = reply.chars().collect();
    let pieces: Vec<String> = chars.chunks(4).map(|c| c.iter().collect()).collect();
    let prompt_tokens = prompt.chars().count();
    let completion_tokens = pieces.len();
    let usage = json!({
        "prompt_tokens": prompt_tokens,
        "completion_tokens": completion_tokens,
        "total_tokens": prompt_tokens + completion_tokens,
    });

    if !request["stream"].as_bool().unwrap_or(false) {
        return Json(json!({
            "id": "chatcmpl-mock",
            "object": "chat.completion",
            "created": 0,
            "model": model,
            "choices": [{"index": 0, "message": {"role": "assistant", "content": reply}, "finish_reason": "stop"}],
            "usage": usage,
        }))
        .into_response();
    }

    let mut events: Vec<Value> = pieces.iter().map(|p| chunk(&model, json!({"content": p}), None)).collect();
    events.push(chunk(&model, json!({}), Some("stop")));
    // 和 OpenAI 一样：只有请求里带了 stream_options.include_usage 才在最后返回用量
    if request["stream_options"]["include_usage"].as_bool().unwrap_or(false) {
        let mut last = chunk(&model, json!({}), None);
        last["choices"] = json!([]);
        last["usage"] = usage;
        events.push(last);
    }
    let mut lines: Vec<String> = events.iter().map(|e| format!("data: {e}\n\n")).collect();
    lines.push("data: [DONE]\n\n".to_owned());

    // 每块之间停 80ms，模拟逐字输出
    let body = stream::iter(lines).then(|line| async move {
        tokio::time::sleep(Duration::from_millis(80)).await;
        Ok::<_, Infallible>(line)
    });
    ([(header::CONTENT_TYPE, "text/event-stream")], Body::from_stream(body)).into_response()
}

fn chunk(model: &str, delta: Value, finish_reason: Option<&str>) -> Value {
    json!({
        "id": "chatcmpl-mock",
        "object": "chat.completion.chunk",
        "created": 0,
        "model": model,
        "choices": [{"index": 0, "delta": delta, "finish_reason": finish_reason}],
    })
}

fn last_user_message(request: &Value) -> String {
    request["messages"]
        .as_array()
        .and_then(|messages| messages.iter().rev().find(|m| m["role"] == "user"))
        .and_then(|m| m["content"].as_str())
        .unwrap_or("")
        .to_owned()
}

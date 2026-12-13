use std::sync::Arc;

use auth::Principal;
use axum::body::Body;
use axum::extract::rejection::BytesRejection;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use billing::{MeteredStream, Outcome, Ticket, Tokens, UsageRecord};
use bytes::Bytes;
use protocol::openai::{ChatCompletionRequest, inspect_response};
use providers::{AttemptError, ByteStream, Upstream};
use serde_json::{Value, json};
use store::Snapshot;
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;

/// 鉴权中间件：校验令牌，把调用方信息放进请求扩展里给后面的 handler 用。
pub async fn require_token(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let principal = authenticate(&state.snapshot(), request.headers())?;
    request.extensions_mut().insert(principal);
    Ok(next.run(request).await)
}

/// `GET /v1/models`：只列出当前令牌能用的模型。
pub async fn list_models(
    State(state): State<AppState>,
    Extension(principal): Extension<Arc<Principal>>,
) -> Json<Value> {
    let snapshot = state.snapshot();
    let data: Vec<Value> = snapshot
        .router
        .models()
        .into_iter()
        .filter(|model| principal.can_use(model))
        .map(|id| {
            let owned_by = id.split_once('/').map_or("ferroute", |(vendor, _)| vendor);
            json!({"id": id, "object": "model", "created": 0, "owned_by": owned_by})
        })
        .collect();
    Json(json!({"object": "list", "data": data}))
}

/// `POST /v1/chat/completions`
pub async fn chat_completions(
    State(state): State<AppState>,
    Extension(principal): Extension<Arc<Principal>>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, ApiError> {
    let body = body.map_err(|r| ApiError::new(r.status(), "invalid_request_error", None, r.body_text()))?;
    let request: ChatCompletionRequest =
        serde_json::from_slice(&body).map_err(|e| ApiError::bad_request(format!("请求体不是合法的 JSON: {e}")))?;
    let model = request.model.clone();
    if !principal.can_use(&model) {
        return Err(ApiError::model_forbidden(&model));
    }
    let snapshot = state.snapshot();
    let candidates = snapshot.router.candidates(&model);
    if candidates.is_empty() {
        return Err(ApiError::model_not_found(&model));
    }

    // 从这里开始，不管请求怎么结束都会留下一条用量记录（见 billing::Ticket）
    let request_id = Uuid::now_v7().to_string();
    let mut record = UsageRecord::new(
        request_id.clone(),
        principal.token_name.clone(),
        principal.owner.clone(),
        principal.team.clone(),
        model.clone(),
        request.is_stream(),
    );
    record.user_id = Some(principal.user_id);
    record.token_id = Some(principal.token_id);
    let mut ticket = Ticket::new(state.usage.clone(), snapshot.price(&model), request.estimate_prompt_tokens(), record);

    let mut last_error = None;
    for channel in candidates {
        let Some(upstream_model) = channel.upstream_model(&model) else {
            continue;
        };
        let upstream_request = request.for_upstream(upstream_model);
        let record = ticket.record_mut();
        record.attempts += 1;
        record.channel = Some(channel.name().to_owned());

        match providers::chat_completions(state.upstreams.for_base_url(channel.base_url()), &channel, &upstream_request)
            .await
        {
            Ok(Upstream::Complete { status, content_type, body }) => {
                ticket.record_mut().http_status = status.as_u16();
                let (usage, completion_estimate) = inspect_response(&body);
                let tokens = match usage {
                    Some(usage) => Tokens::Reported(usage),
                    None => Tokens::Estimated { prompt: ticket.prompt_estimate(), completion: completion_estimate },
                };
                ticket.finish(Outcome::Ok, tokens, None);
                return Ok(complete_response(status, content_type, body, &request_id));
            }
            Ok(Upstream::Stream { first, rest }) => {
                let ttft = ticket.elapsed_ms();
                let record = ticket.record_mut();
                record.http_status = StatusCode::OK.as_u16();
                record.ttft_ms = Some(ttft);
                let stream =
                    MeteredStream::new(first, rest, channel.idle_timeout(), ticket, request.wants_stream_usage());
                return Ok(stream_response(stream, &request_id));
            }
            Err(AttemptError::Fatal { status, body }) => {
                // 请求本身有问题，换渠道也没用，把上游的错误原样还给客户端
                ticket.record_mut().http_status = status.as_u16();
                ticket.finish(Outcome::UpstreamError, Tokens::Zero, Some(format!("上游拒绝了请求（{status}）")));
                return Ok(complete_response(status, None, body, &request_id));
            }
            Err(error) => {
                tracing::warn!(%request_id, channel = channel.name(), %error, "渠道调用失败，换下一个");
                last_error = Some(error);
            }
        }
    }

    // 所有渠道都失败了。最后一个错误是上游的 HTTP 响应（比如 429）就原样返回，
    // 客户端可以据此退避重试；网络错误、超时之类返回 502。
    let message = last_error
        .as_ref()
        .map_or_else(|| "没有可用的渠道".to_owned(), |e| format!("所有渠道都调用失败，最后一个错误：{e}"));
    let response = match last_error {
        Some(AttemptError::Retryable { status: Some(status), body: Some(body), .. }) => {
            complete_response(status, None, body, &request_id)
        }
        _ => {
            let mut response = ApiError::upstream(StatusCode::BAD_GATEWAY, message.clone()).into_response();
            insert_request_id(response.headers_mut(), &request_id);
            response
        }
    };
    ticket.record_mut().http_status = response.status().as_u16();
    ticket.finish(Outcome::UpstreamError, Tokens::Zero, Some(message));
    Ok(response)
}

fn authenticate(snapshot: &Snapshot, headers: &HeaderMap) -> Result<Arc<Principal>, ApiError> {
    // OpenAI SDK 用 Authorization: Bearer，Anthropic SDK 用 x-api-key，两种都认
    let key = bearer_token(headers)
        .or_else(|| headers.get("x-api-key").and_then(|v| v.to_str().ok()))
        .ok_or_else(ApiError::unauthorized)?;
    snapshot.auth.authenticate(key.trim()).ok_or_else(ApiError::unauthorized)
}

fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then_some(token)
}

fn complete_response(status: StatusCode, content_type: Option<HeaderValue>, body: Bytes, request_id: &str) -> Response {
    let mut response = (status, body).into_response();
    let headers = response.headers_mut();
    let content_type = content_type.unwrap_or_else(|| HeaderValue::from_static("application/json"));
    headers.insert(header::CONTENT_TYPE, content_type);
    insert_request_id(headers, request_id);
    response
}

fn stream_response(stream: MeteredStream<ByteStream>, request_id: &str) -> Response {
    let mut response = Response::new(Body::from_stream(stream));
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    // 告诉前面的 Nginx 不要缓冲，否则客户端看不到逐字输出
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    insert_request_id(headers, request_id);
    response
}

fn insert_request_id(headers: &mut HeaderMap, request_id: &str) {
    if let Ok(value) = HeaderValue::from_str(request_id) {
        headers.insert("x-request-id", value);
    }
}

//! 网关的 HTTP 服务：
//! - 数据面 /v1/*：用 API 令牌调用，转发给厂商并记录用量
//! - 控制台接口 /api/*：网页用，登录后管理令牌、查看用量；管理员管理用户、渠道和价格
//! - 其余路径：网页本身

mod console;
mod error;
mod handlers;
mod state;
mod web;

pub use state::{AppState, Reloader, SnapshotCell, Upstreams};

use std::time::Duration;

use axum::extract::DefaultBodyLimit;
use axum::http::HeaderName;
use axum::routing::{get, post};
use axum::{Router, middleware};
use tower_http::cors::{AllowHeaders, Any, CorsLayer};

pub fn build_app(state: AppState, max_body_bytes: usize) -> Router {
    // 鉴权放在中间件里：先校验令牌，再读请求体，避免没有令牌的人也能让网关读几十 MB 的数据
    let api = Router::new()
        .route("/v1/models", get(handlers::list_models))
        .route("/v1/chat/completions", post(handlers::chat_completions))
        .route_layer(middleware::from_fn_with_state(state.clone(), handlers::require_token))
        // CORS 只开给 /v1：控制台接口靠 cookie 登录，不能让别的网站调用
        .layer(cors());

    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .merge(api)
        .merge(console::routes())
        .fallback(web::fallback)
        .layer(DefaultBodyLimit::max(max_body_bytes))
        .with_state(state)
}

/// 允许网页里的客户端直接调用 API。
///
/// /v1 的鉴权只看请求头里的令牌、不用 cookie，所以放开所有来源也不会让别的网站冒用使用者的身份。
/// 允许的请求头不能写成 "*"：浏览器规定 Authorization 不在通配符范围内，必须原样列出，
/// 所以这里把预检请求里问到的请求头原样返回。
fn cors() -> CorsLayer {
    CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(AllowHeaders::mirror_request())
        .expose_headers([HeaderName::from_static("x-request-id")])
        .max_age(Duration::from_secs(24 * 60 * 60))
}

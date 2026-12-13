//! 网页本身：编译好的前端（web/dist）打包进程序，部署时只有一个文件。
//! 单页应用，除了静态文件以外的路径都返回 index.html，由前端自己处理路由。

use std::borrow::Cow;

use axum::Json;
use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use rust_embed::Embed;
use serde_json::json;

use crate::error::ApiError;

/// 编译时打包；开发时（debug 编译）直接读磁盘上的文件，前端重新编译后刷新页面就能看到。
#[derive(Embed)]
#[folder = "../../web/dist"]
#[allow_missing = true]
struct Assets;

/// 网页的安全设置：只加载自己的脚本，不允许被别的网站嵌入。
const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; \
     font-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; \
     form-action 'self'";

/// 没有匹配到任何接口的请求。
pub(crate) async fn fallback(method: Method, uri: Uri) -> Response {
    let path = uri.path();
    if path == "/api" || path.starts_with("/api/") {
        return (StatusCode::NOT_FOUND, Json(json!({"error": "接口不存在"}))).into_response();
    }
    if path.starts_with("/v1/") {
        let message = format!("接口 {path} 不存在");
        return ApiError::new(StatusCode::NOT_FOUND, "invalid_request_error", Some("unknown_url"), message)
            .into_response();
    }
    if method != Method::GET && method != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }

    let file = path.trim_start_matches('/');
    if !file.is_empty() {
        if let Some(asset) = Assets::get(file) {
            // 打包工具给 assets 目录里的文件名加了内容哈希，可以一直缓存
            let cache = if file.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
            return asset_response(asset.data, asset.metadata.mimetype(), cache);
        }
        // 像文件的路径（有扩展名）找不到就是 404，不返回首页
        if file.rsplit('/').next().is_some_and(|name| name.contains('.')) {
            return StatusCode::NOT_FOUND.into_response();
        }
    }
    match Assets::get("index.html") {
        Some(index) => asset_response(index.data, "text/html; charset=utf-8", "no-cache"),
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            "这个程序编译时没有带上网页：先在 web 目录运行 npm ci && npm run build，再重新编译 ferroute",
        )
            .into_response(),
    }
}

fn asset_response(data: Cow<'static, [u8]>, content_type: &str, cache: &'static str) -> Response {
    let body = match data {
        Cow::Borrowed(bytes) => Bytes::from_static(bytes),
        Cow::Owned(bytes) => Bytes::from(bytes),
    };
    let mut response = Response::new(Body::from(body));
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(content_type) {
        headers.insert(header::CONTENT_TYPE, value);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    security_headers(headers);
    response
}

fn security_headers(headers: &mut HeaderMap) {
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(CSP));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("same-origin"));
}

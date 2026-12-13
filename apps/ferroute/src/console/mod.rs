//! 网页控制台的接口（/api/*）：登录、个人的令牌和用量，以及管理员的用户、渠道、价格管理。
//!
//! 用 cookie 登录。防跨站请求伪造：cookie 设了 SameSite=Lax，改东西的请求只接受同源的
//! （看 Sec-Fetch-Site 和 Origin），而且 /api 不开放 CORS，别的网站读不到响应。

mod admin;
mod auth;
mod limiter;
mod me;
mod reports;

pub(crate) use limiter::LoginGuard;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{ConnectInfo, FromRequest, FromRequestParts, Query, Request};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::de::DeserializeOwned;
use serde_json::json;
use store::users::User;
use store::{StoreError, sessions};

use crate::state::AppState;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/login", post(auth::login))
        .route("/api/logout", post(auth::logout))
        .route("/api/me", get(auth::me))
        .route("/api/me/password", post(auth::change_password))
        .route("/api/me/tokens", get(me::list_tokens).post(me::create_token))
        .route("/api/me/tokens/{id}", axum::routing::patch(me::update_token).delete(me::delete_token))
        .route("/api/me/models", get(me::models))
        .route("/api/me/usage", get(me::usage))
        .route("/api/me/logs", get(me::logs))
        .route("/api/admin/usage", get(admin::usage))
        .route("/api/admin/logs", get(admin::logs))
        .route("/api/admin/users", get(admin::list_users).post(admin::create_user))
        .route("/api/admin/users/{id}", axum::routing::patch(admin::update_user).delete(admin::delete_user))
        .route("/api/admin/users/{id}/password", post(admin::reset_password))
        .route("/api/admin/tokens", get(admin::list_tokens).post(admin::create_token))
        .route("/api/admin/tokens/{id}", axum::routing::patch(admin::update_token).delete(admin::delete_token))
        .route("/api/admin/channels", get(admin::list_channels).post(admin::create_channel))
        .route("/api/admin/channels/{id}", put(admin::update_channel).delete(admin::delete_channel))
        .route("/api/admin/channels/{id}/test", post(admin::test_channel))
        .route("/api/admin/models", get(admin::list_models))
        .route("/api/admin/prices/{*model}", put(admin::set_price).delete(admin::delete_price))
        .route("/api/admin/settings", get(admin::settings).put(admin::update_settings))
        .route_layer(middleware::from_fn(same_origin_only))
}

/// 控制台接口的错误：`{"error": "给人看的说明"}`。
#[derive(Debug)]
pub(crate) struct ConsoleError {
    status: StatusCode,
    message: String,
}

impl ConsoleError {
    pub(crate) fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self { status, message: message.into() }
    }

    pub(crate) fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }

    pub(crate) fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "还没登录，或者登录已经过期")
    }

    pub(crate) fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, message)
    }
}

impl From<StoreError> for ConsoleError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::NotFound(message) => Self::new(StatusCode::NOT_FOUND, message),
            StoreError::Conflict(message) => Self::new(StatusCode::CONFLICT, message),
            StoreError::Invalid(message) => Self::bad_request(message),
            error => {
                tracing::error!(%error, "控制台接口出错");
                Self::new(StatusCode::INTERNAL_SERVER_ERROR, "服务器出错了，详情见网关日志")
            }
        }
    }
}

impl IntoResponse for ConsoleError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({"error": self.message}))).into_response()
    }
}

pub(crate) type ApiResult<T> = Result<T, ConsoleError>;

/// 已登录的账号，以及这次登录的 cookie 值。
pub(crate) struct CurrentUser {
    pub user: User,
    pub session: String,
}

impl FromRequestParts<AppState> for CurrentUser {
    type Rejection = ConsoleError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let session = session_cookie(&parts.headers).ok_or_else(ConsoleError::unauthorized)?;
        let raw = session.clone();
        let user = state.db().call(move |c| sessions::lookup(c, &raw)).await?.ok_or_else(ConsoleError::unauthorized)?;
        Ok(Self { user, session })
    }
}

/// 已登录的管理员。
pub(crate) struct Admin(pub CurrentUser);

impl FromRequestParts<AppState> for Admin {
    type Rejection = ConsoleError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let current = CurrentUser::from_request_parts(parts, state).await?;
        if !current.user.is_admin() {
            return Err(ConsoleError::forbidden("只有管理员能做这个操作"));
        }
        Ok(Self(current))
    }
}

/// JSON 请求体。格式不对时返回控制台格式的错误。
pub(crate) struct Input<T>(pub T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequest<S> for Input<T> {
    type Rejection = ConsoleError;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        Json::<T>::from_request(request, state).await.map(|Json(value)| Self(value)).map_err(
            |rejection: JsonRejection| {
                ConsoleError::new(rejection.status(), format!("请求内容不对：{}", rejection.body_text()))
            },
        )
    }
}

/// 查询参数。格式不对时返回控制台格式的错误。
pub(crate) struct Params<T>(pub T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequestParts<S> for Params<T> {
    type Rejection = ConsoleError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        Query::<T>::from_request_parts(parts, state).await.map(|Query(value)| Self(value)).map_err(
            |rejection: QueryRejection| ConsoleError::bad_request(format!("参数不对：{}", rejection.body_text())),
        )
    }
}

/// 发请求的客户端的 IP。网关在本机的反向代理（Caddy、Nginx）后面时，取代理填的 X-Forwarded-For。
pub(crate) struct ClientIp(pub IpAddr);

impl<S: Send + Sync> FromRequestParts<S> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let peer = parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|info| info.0.ip());
        // 只有直接连上来的是本机（也就是本机的反向代理）时才相信 X-Forwarded-For，否则谁都能伪造
        let behind_local_proxy = peer.is_none_or(|ip| ip.is_loopback());
        let forwarded = behind_local_proxy
            .then(|| parts.headers.get("x-forwarded-for")?.to_str().ok()?.rsplit(',').next()?.trim().parse().ok())
            .flatten();
        Ok(Self(forwarded.or(peer).unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED))))
    }
}

pub(crate) const SESSION_COOKIE: &str = "ferroute_session";
/// cookie 最长保留 30 天；数据库里的会话 7 天不用就失效（见 store::sessions）。
const COOKIE_MAX_AGE_SECS: u64 = 30 * 24 * 3600;

fn session_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == SESSION_COOKIE)
        .map(|(_, value)| value.to_owned())
        .filter(|value| value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// 登录成功时下发的 cookie。经 HTTPS 访问时加上 Secure。
fn session_cookie_header(headers: &HeaderMap, value: &str, max_age: u64) -> HeaderValue {
    let secure = headers.get("x-forwarded-proto").is_some_and(|proto| proto.as_bytes() == b"https");
    let cookie = format!(
        "{SESSION_COOKIE}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{}",
        if secure { "; Secure" } else { "" }
    );
    HeaderValue::from_str(&cookie).expect("cookie 里只有 ASCII 字符")
}

/// 改东西的请求只接受同源的：浏览器会带上 Sec-Fetch-Site 和 Origin，跨站的直接拒绝。
async fn same_origin_only(request: Request, next: Next) -> Result<Response, ConsoleError> {
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        let headers = request.headers();
        let fetch_site = headers.get("sec-fetch-site").map(HeaderValue::as_bytes);
        if fetch_site.is_some_and(|site| site != b"same-origin" && site != b"none") {
            return Err(ConsoleError::forbidden("拒绝跨站请求"));
        }
        if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
            let origin_host = origin.split_once("://").map_or(origin, |(_, rest)| rest);
            let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
            if host != Some(origin_host) {
                return Err(ConsoleError::forbidden("拒绝跨站请求"));
            }
        }
    }
    Ok(next.run(request).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_session_cookie() {
        let mut headers = HeaderMap::new();
        let value = "ab".repeat(32);
        headers.insert(header::COOKIE, format!("other=1; {SESSION_COOKIE}={value}").parse().unwrap());
        assert_eq!(session_cookie(&headers), Some(value));
        headers.insert(header::COOKIE, format!("{SESSION_COOKIE}=short").parse().unwrap());
        assert_eq!(session_cookie(&headers), None, "格式不对的直接忽略");
    }

    #[test]
    fn secure_cookies_over_https() {
        let mut headers = HeaderMap::new();
        let plain = session_cookie_header(&headers, "v", 10);
        assert!(!plain.to_str().unwrap().contains("Secure"));
        headers.insert("x-forwarded-proto", "https".parse().unwrap());
        let secure = session_cookie_header(&headers, "v", 10);
        assert!(secure.to_str().unwrap().ends_with("; Secure"));
        assert!(secure.to_str().unwrap().contains("HttpOnly; SameSite=Lax"));
    }
}

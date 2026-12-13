//! 登录、退出、当前账号、改密码。

use std::sync::OnceLock;

use auth::password;
use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use store::users::{self, User};
use store::{StoreError, sessions};

use super::{ApiResult, COOKIE_MAX_AGE_SECS, ClientIp, ConsoleError, CurrentUser, Input, session_cookie_header};
use crate::state::AppState;

#[derive(Deserialize)]
pub(crate) struct LoginInput {
    username: String,
    password: String,
}

/// `POST /api/login`：成功时下发会话 cookie，返回账号信息。
pub(crate) async fn login(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Input(input): Input<LoginInput>,
) -> ApiResult<Response> {
    if let Err(wait) = state.login.check(ip) {
        let minutes = wait.as_secs().div_ceil(60);
        return Err(ConsoleError::new(StatusCode::TOO_MANY_REQUESTS, format!("输错太多次了，请 {minutes} 分钟后再试")));
    }
    let username = input.username.clone();
    let found = state.db().call(move |c| users::find_for_login(c, &username)).await?;
    // 用户名不存在也算一次哈希，不让人从响应快慢猜出哪些用户名存在
    let hash = found.as_ref().map(|(_, hash)| hash.clone());
    let password = input.password;
    let correct =
        state.login.hashing(move || password::verify(&password, hash.as_deref().unwrap_or_else(|| dummy_hash()))).await;
    let Some((user, _)) = found.filter(|_| correct) else {
        state.login.failed(ip);
        return Err(ConsoleError::new(StatusCode::UNAUTHORIZED, "用户名或密码不对"));
    };
    if !user.enabled {
        return Err(ConsoleError::forbidden("账号已经停用，请联系管理员"));
    }
    state.login.succeeded(ip);

    let user_id = user.id;
    let session = state.db().call(move |c| sessions::create(c, user_id)).await?;
    let cookie = session_cookie_header(&headers, &session, COOKIE_MAX_AGE_SECS);
    tracing::info!(username = %user.username, %ip, "网页登录");
    Ok(([(header::SET_COOKIE, cookie)], Json(user)).into_response())
}

/// `POST /api/logout`
pub(crate) async fn logout(State(state): State<AppState>, headers: HeaderMap) -> ApiResult<Response> {
    if let Some(session) = super::session_cookie(&headers) {
        state.db().call(move |c| sessions::delete(c, &session)).await?;
    }
    let cookie = session_cookie_header(&headers, "", 0);
    Ok(([(header::SET_COOKIE, cookie)], StatusCode::NO_CONTENT).into_response())
}

/// `GET /api/me`：当前登录的账号。
pub(crate) async fn me(current: CurrentUser) -> Json<User> {
    Json(current.user)
}

#[derive(Deserialize)]
pub(crate) struct ChangePasswordInput {
    old_password: String,
    new_password: String,
}

/// `POST /api/me/password`：改自己的密码。别处的登录全部失效，当前这次保留。
pub(crate) async fn change_password(
    State(state): State<AppState>,
    current: CurrentUser,
    Input(input): Input<ChangePasswordInput>,
) -> ApiResult<StatusCode> {
    password::check(&input.new_password).map_err(ConsoleError::bad_request)?;
    let user_id = current.user.id;
    let stored = state.db().call(move |c| users::password_hash(c, user_id)).await?.unwrap_or_default();
    let ChangePasswordInput { old_password, new_password } = input;
    let new_hash = state
        .login
        .hashing(move || password::verify(&old_password, &stored).then(|| password::hash(&new_password)))
        .await
        .ok_or_else(|| ConsoleError::bad_request("原密码不对"))?;
    let session = current.session;
    state
        .db()
        .call(move |c| {
            users::set_password(c, user_id, &new_hash)?;
            sessions::delete_for_user(c, user_id, Some(&session))?;
            Ok::<_, StoreError>(())
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 用户名不存在时拿来比对的哈希，只算一次。
fn dummy_hash() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| password::hash("ferroute-dummy-password"))
}

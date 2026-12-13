//! 管理页：用户、令牌、渠道、模型价格、设置，以及全部用量和调用记录。
//!
//! 改了会影响数据面的东西（账号、令牌、渠道、价格）之后，马上重新加载快照，改完就生效。

use std::time::{Duration, Instant};

use auth::password;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use billing::Price;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use store::channels::{self, ChannelInput, ChannelView};
use store::prices::{self, ModelRow};
use store::tokens::{self, CreatedToken, Token, TokenPatch};
use store::users::{self, NewUser, Role, User, UserPatch, UserRow};
use store::{StoreError, sessions, settings};

use super::reports::{self, LogParams, Logs, RangeParams, Scope, Summary};
use super::{Admin, ApiResult, ConsoleError, Input, Params};
use crate::state::AppState;

// ── 用量 ─────────────────────────────────────────────────────

/// `GET /api/admin/usage`
pub(crate) async fn usage(
    State(state): State<AppState>,
    _admin: Admin,
    Params(params): Params<RangeParams>,
) -> ApiResult<Json<Summary>> {
    Ok(Json(reports::summary(&state, params, Scope::Everyone).await?))
}

/// `GET /api/admin/logs`
pub(crate) async fn logs(
    State(state): State<AppState>,
    _admin: Admin,
    Params(params): Params<LogParams>,
) -> ApiResult<Json<Logs>> {
    Ok(Json(reports::logs(&state, params, Scope::Everyone).await?))
}

// ── 用户 ─────────────────────────────────────────────────────

/// `GET /api/admin/users`
pub(crate) async fn list_users(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Vec<UserRow>>> {
    Ok(Json(state.db().call(|c| users::list(c)).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NewUserInput {
    username: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    team: Option<String>,
    #[serde(default = "default_role")]
    role: Role,
    #[serde(default = "all_models")]
    models: Vec<String>,
    /// 不填就随机生成一个，在返回值里给出
    #[serde(default)]
    password: Option<String>,
}

fn default_role() -> Role {
    Role::User
}

fn all_models() -> Vec<String> {
    vec!["*".to_owned()]
}

/// 新建账号或者重置密码的结果。`password` 只在密码是随机生成的时候有。
#[derive(Serialize)]
pub(crate) struct WithPassword<T> {
    #[serde(flatten)]
    inner: T,
    password: Option<String>,
}

/// `POST /api/admin/users`
pub(crate) async fn create_user(
    State(state): State<AppState>,
    _admin: Admin,
    Input(input): Input<NewUserInput>,
) -> ApiResult<(StatusCode, Json<WithPassword<User>>)> {
    let (password, generated) = choose_password(input.password)?;
    let hash = state.login.hashing(move || password::hash(&password)).await;
    let new = NewUser {
        username: input.username,
        display_name: input.display_name,
        team: input.team,
        role: input.role,
        models: input.models,
        password_hash: Some(hash),
    };
    let user = state.db().call(move |c| users::create(c, new)).await?;
    Ok((StatusCode::CREATED, Json(WithPassword { inner: user, password: generated })))
}

/// `PATCH /api/admin/users/{id}`
pub(crate) async fn update_user(
    State(state): State<AppState>,
    Admin(me): Admin,
    Path(id): Path<i64>,
    Input(patch): Input<UserPatch>,
) -> ApiResult<Json<User>> {
    if id == me.user.id && patch.enabled == Some(false) {
        return Err(ConsoleError::bad_request("不能停用自己的账号"));
    }
    let user = state.db().call(move |c| users::update(c, id, patch)).await?;
    state.reloader().reload().await?;
    Ok(Json(user))
}

/// `DELETE /api/admin/users/{id}`：连同这个账号的令牌一起删除，历史用量保留。
pub(crate) async fn delete_user(
    State(state): State<AppState>,
    Admin(me): Admin,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    if id == me.user.id {
        return Err(ConsoleError::bad_request("不能删除自己的账号"));
    }
    state.db().call(move |c| users::delete(c, id)).await?;
    state.reloader().reload().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ResetPasswordInput {
    #[serde(default)]
    password: Option<String>,
}

/// `POST /api/admin/users/{id}/password`：重置密码，这个账号的登录全部失效。
pub(crate) async fn reset_password(
    State(state): State<AppState>,
    _admin: Admin,
    Path(id): Path<i64>,
    Input(input): Input<ResetPasswordInput>,
) -> ApiResult<Json<WithPassword<()>>> {
    let (password, generated) = choose_password(input.password)?;
    let hash = state.login.hashing(move || password::hash(&password)).await;
    state
        .db()
        .call(move |c| {
            users::set_password(c, id, &hash)?;
            sessions::delete_for_user(c, id, None)
        })
        .await?;
    Ok(Json(WithPassword { inner: (), password: generated }))
}

/// 管理员填了密码就用它，没填就随机生成一个。返回（密码，要显示给管理员的随机密码）。
fn choose_password(given: Option<String>) -> ApiResult<(String, Option<String>)> {
    match given.filter(|p| !p.is_empty()) {
        Some(password) => {
            password::check(&password).map_err(ConsoleError::bad_request)?;
            Ok((password, None))
        }
        None => {
            let password = password::generate();
            Ok((password.clone(), Some(password)))
        }
    }
}

// ── 令牌 ─────────────────────────────────────────────────────

/// `GET /api/admin/tokens`：所有人的令牌。
pub(crate) async fn list_tokens(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Vec<Token>>> {
    Ok(Json(state.db().call(|c| tokens::list(c, None)).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NewTokenInput {
    user_id: i64,
    name: String,
    #[serde(default)]
    models: Vec<String>,
}

/// `POST /api/admin/tokens`：给某个账号建令牌，比如给服务器上跑的程序用。
pub(crate) async fn create_token(
    State(state): State<AppState>,
    _admin: Admin,
    Input(input): Input<NewTokenInput>,
) -> ApiResult<(StatusCode, Json<CreatedToken>)> {
    let created = state
        .db()
        .call(move |c| {
            users::get(c, input.user_id)?;
            tokens::create(c, input.user_id, &input.name, input.models)
        })
        .await?;
    state.reloader().reload().await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `PATCH /api/admin/tokens/{id}`
pub(crate) async fn update_token(
    State(state): State<AppState>,
    _admin: Admin,
    Path(id): Path<i64>,
    Input(patch): Input<TokenPatch>,
) -> ApiResult<Json<Token>> {
    let token = state.db().call(move |c| tokens::update(c, id, patch)).await?;
    state.reloader().reload().await?;
    Ok(Json(token))
}

/// `DELETE /api/admin/tokens/{id}`
pub(crate) async fn delete_token(
    State(state): State<AppState>,
    _admin: Admin,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    state.db().call(move |c| tokens::delete(c, id)).await?;
    state.reloader().reload().await?;
    Ok(StatusCode::NO_CONTENT)
}

// ── 渠道 ─────────────────────────────────────────────────────

/// `GET /api/admin/channels`：key 只显示开头和末尾几位。
pub(crate) async fn list_channels(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Vec<ChannelView>>> {
    let secret = state.secret();
    Ok(Json(state.db().call(move |c| channels::list(c, &secret)).await?))
}

/// `POST /api/admin/channels`
pub(crate) async fn create_channel(
    State(state): State<AppState>,
    _admin: Admin,
    Input(input): Input<ChannelInput>,
) -> ApiResult<(StatusCode, Json<ChannelView>)> {
    let secret = state.secret();
    let view = state.db().call(move |c| channels::create(c, &secret, input)).await?;
    state.reloader().reload().await?;
    Ok((StatusCode::CREATED, Json(view)))
}

/// `PUT /api/admin/channels/{id}`：整个替换；key 按 keep_keys（保留哪几个旧 key）和 add_keys 拼起来。
pub(crate) async fn update_channel(
    State(state): State<AppState>,
    _admin: Admin,
    Path(id): Path<i64>,
    Input(input): Input<ChannelInput>,
) -> ApiResult<Json<ChannelView>> {
    let secret = state.secret();
    let view = state.db().call(move |c| channels::update(c, &secret, id, input)).await?;
    state.reloader().reload().await?;
    Ok(Json(view))
}

/// `DELETE /api/admin/channels/{id}`
pub(crate) async fn delete_channel(
    State(state): State<AppState>,
    _admin: Admin,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    state.db().call(move |c| channels::delete(c, id)).await?;
    state.reloader().reload().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
pub(crate) struct ChannelTest {
    ok: bool,
    latency_ms: u64,
    status: Option<u16>,
    /// 厂商列出的模型 id，填模型时可以参考
    models: Vec<String>,
    error: Option<String>,
}

/// `POST /api/admin/channels/{id}/test`：用第一个 key 请求厂商的 /models，看看地址和 key 对不对。
/// 列模型不收费，不会产生用量。
pub(crate) async fn test_channel(
    State(state): State<AppState>,
    _admin: Admin,
    Path(id): Path<i64>,
) -> ApiResult<Json<ChannelTest>> {
    let secret = state.secret();
    let config = state.db().call(move |c| channels::config(c, &secret, id)).await?;
    let key = config.keys.first().ok_or_else(|| ConsoleError::bad_request("这个渠道还没有 key"))?;
    let url = format!("{}/models", config.base_url.trim_end_matches('/'));
    let started = Instant::now();
    let result = state
        .upstreams
        .for_base_url(&config.base_url)
        .get(&url)
        .bearer_auth(key)
        .timeout(Duration::from_secs(20))
        .send()
        .await;
    let response = match result {
        Ok(response) => response,
        Err(error) => {
            let latency_ms = elapsed_ms(started);
            let error = Some(format!("连不上 {url}：{error}"));
            return Ok(Json(ChannelTest { ok: false, latency_ms, status: None, models: vec![], error }));
        }
    };
    let status = response.status();
    let body = response.bytes().await.unwrap_or_default();
    let latency_ms = elapsed_ms(started);
    if !status.is_success() {
        let text: String = String::from_utf8_lossy(&body).chars().take(300).collect();
        let error = Some(format!("厂商返回 {status}：{text}"));
        return Ok(Json(ChannelTest { ok: false, latency_ms, status: Some(status.as_u16()), models: vec![], error }));
    }
    let models = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|v| {
            let items = v.get("data")?.as_array()?;
            Some(items.iter().filter_map(|m| Some(m.get("id")?.as_str()?.to_owned())).collect())
        })
        .unwrap_or_default();
    Ok(Json(ChannelTest { ok: true, latency_ms, status: Some(status.as_u16()), models, error: None }))
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

// ── 模型价格和设置 ────────────────────────────────────────────

#[derive(Serialize)]
pub(crate) struct ModelCatalog {
    currency: String,
    models: Vec<ModelRow>,
}

/// `GET /api/admin/models`：渠道里配了的模型和设了价格的模型。
pub(crate) async fn list_models(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<ModelCatalog>> {
    let catalog = state
        .db()
        .call(|c| Ok::<_, StoreError>(ModelCatalog { currency: settings::currency(c)?, models: prices::catalog(c)? }))
        .await?;
    Ok(Json(catalog))
}

/// `PUT /api/admin/prices/{模型名}`：模型名里有斜杠，所以放在路径最后。
pub(crate) async fn set_price(
    State(state): State<AppState>,
    _admin: Admin,
    Path(model): Path<String>,
    Input(price): Input<Price>,
) -> ApiResult<StatusCode> {
    state.db().call(move |c| prices::set(c, &model, price)).await?;
    state.reloader().reload().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/admin/prices/{模型名}`
pub(crate) async fn delete_price(
    State(state): State<AppState>,
    _admin: Admin,
    Path(model): Path<String>,
) -> ApiResult<StatusCode> {
    state.db().call(move |c| prices::delete(c, &model)).await?;
    state.reloader().reload().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    currency: String,
}

/// `GET /api/admin/settings`
pub(crate) async fn settings(State(state): State<AppState>, _admin: Admin) -> ApiResult<Json<Settings>> {
    let currency = state.db().call(|c| settings::currency(c)).await?;
    Ok(Json(Settings { currency }))
}

/// `PUT /api/admin/settings`
pub(crate) async fn update_settings(
    State(state): State<AppState>,
    _admin: Admin,
    Input(input): Input<Settings>,
) -> ApiResult<Json<Settings>> {
    let currency = state.db().call(move |c| settings::set_currency(c, &input.currency)).await?;
    Ok(Json(Settings { currency }))
}

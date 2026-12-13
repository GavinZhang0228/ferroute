//! 个人页：自己的令牌、能用的模型、用量和调用记录。

use auth::ModelScope;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use billing::Price;
use serde::{Deserialize, Serialize};
use store::tokens::{self, CreatedToken, Token, TokenPatch};
use store::{StoreError, settings};

use super::reports::{self, LogParams, Logs, RangeParams, Scope, Summary};
use super::{ApiResult, CurrentUser, Input, Params};
use crate::state::AppState;

/// `GET /api/me/tokens`
pub(crate) async fn list_tokens(State(state): State<AppState>, current: CurrentUser) -> ApiResult<Json<Vec<Token>>> {
    let user_id = current.user.id;
    Ok(Json(state.db().call(move |c| tokens::list(c, Some(user_id))).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NewToken {
    name: String,
    /// 不填表示不收窄：账号能用什么，这个令牌就能用什么
    #[serde(default)]
    models: Vec<String>,
}

/// `POST /api/me/tokens`：返回的明文只有这一次。
pub(crate) async fn create_token(
    State(state): State<AppState>,
    current: CurrentUser,
    Input(input): Input<NewToken>,
) -> ApiResult<(StatusCode, Json<CreatedToken>)> {
    let user_id = current.user.id;
    let created = state.db().call(move |c| tokens::create(c, user_id, &input.name, input.models)).await?;
    state.reloader().reload().await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `PATCH /api/me/tokens/{id}`：改名、停用、收窄模型。
pub(crate) async fn update_token(
    State(state): State<AppState>,
    current: CurrentUser,
    Path(id): Path<i64>,
    Input(patch): Input<TokenPatch>,
) -> ApiResult<Json<Token>> {
    let user_id = current.user.id;
    let token = state
        .db()
        .call(move |c| {
            own_token(c, user_id, id)?;
            tokens::update(c, id, patch)
        })
        .await?;
    state.reloader().reload().await?;
    Ok(Json(token))
}

/// `DELETE /api/me/tokens/{id}`
pub(crate) async fn delete_token(
    State(state): State<AppState>,
    current: CurrentUser,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let user_id = current.user.id;
    state
        .db()
        .call(move |c| {
            own_token(c, user_id, id)?;
            tokens::delete(c, id)
        })
        .await?;
    state.reloader().reload().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 别人的令牌当作不存在。
fn own_token(conn: &store::Connection, user_id: i64, id: i64) -> Result<(), StoreError> {
    if tokens::get(conn, id)?.user_id != user_id {
        return Err(StoreError::not_found("令牌不存在"));
    }
    Ok(())
}

#[derive(Serialize)]
pub(crate) struct MyModels {
    currency: String,
    models: Vec<MyModel>,
}

#[derive(Serialize)]
pub(crate) struct MyModel {
    model: String,
    price: Option<Price>,
}

/// `GET /api/me/models`：现在能调用的模型和价格（账号权限以内、并且有渠道可用的）。
pub(crate) async fn models(State(state): State<AppState>, current: CurrentUser) -> ApiResult<Json<MyModels>> {
    let currency = state.db().call(|c| settings::currency(c)).await?;
    let scope = ModelScope::from_list(&current.user.models);
    let snapshot = state.snapshot();
    let models = snapshot
        .router
        .models()
        .into_iter()
        .filter(|model| scope.allows(model))
        .map(|model| MyModel { model: model.to_owned(), price: snapshot.price(model) })
        .collect();
    Ok(Json(MyModels { currency, models }))
}

/// `GET /api/me/usage`
pub(crate) async fn usage(
    State(state): State<AppState>,
    current: CurrentUser,
    Params(params): Params<RangeParams>,
) -> ApiResult<Json<Summary>> {
    Ok(Json(reports::summary(&state, params, Scope::Mine(current.user.id)).await?))
}

/// `GET /api/me/logs`
pub(crate) async fn logs(
    State(state): State<AppState>,
    current: CurrentUser,
    Params(params): Params<LogParams>,
) -> ApiResult<Json<Logs>> {
    Ok(Json(reports::logs(&state, params, Scope::Mine(current.user.id)).await?))
}

//! 用量统计和调用记录：个人页和管理页共用，个人页只能看自己的。

use serde::{Deserialize, Serialize};
use store::usage::{self, Day, Group, LogEntry, Totals, UsageFilter};
use store::{StoreError, settings};

use super::ApiResult;
use crate::state::AppState;

/// 统计的时间范围。`from`、`to` 是 UTC 时间（from 含、to 不含）；`tz` 是本地时间比 UTC 快多少分钟，按本地日期分天。
#[derive(Debug, Deserialize)]
pub(crate) struct RangeParams {
    from: Option<String>,
    to: Option<String>,
    #[serde(default)]
    tz: i32,
    /// 只有管理员能用：只看某个账号
    user_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct LogParams {
    from: Option<String>,
    to: Option<String>,
    model: Option<String>,
    outcome: Option<String>,
    /// 只有管理员能用：只看某个账号
    user_id: Option<i64>,
    token_id: Option<i64>,
    /// 翻页：上一页最后一条的 id
    before: Option<i64>,
    limit: Option<u32>,
}

/// 谁的用量。
#[derive(Clone, Copy)]
pub(crate) enum Scope {
    /// 个人页：只看这个账号的
    Mine(i64),
    /// 管理页：全部
    Everyone,
}

#[derive(Serialize)]
pub(crate) struct Summary {
    currency: String,
    totals: Totals,
    by_day: Vec<Day>,
    by_model: Vec<Group>,
    by_token: Vec<Group>,
    /// 只有管理页有
    #[serde(skip_serializing_if = "Option::is_none")]
    by_user: Option<Vec<Group>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    by_channel: Option<Vec<Group>>,
}

pub(crate) async fn summary(state: &AppState, params: RangeParams, scope: Scope) -> ApiResult<Summary> {
    let filter = UsageFilter {
        from: params.from.as_deref().map(usage::normalize_time).transpose()?,
        to: params.to.as_deref().map(usage::normalize_time).transpose()?,
        user_id: match scope {
            Scope::Mine(user_id) => Some(user_id),
            Scope::Everyone => params.user_id,
        },
        ..Default::default()
    };
    let tz = params.tz;
    let everyone = matches!(scope, Scope::Everyone);
    let summary = state
        .db()
        .call(move |c| {
            Ok::<_, StoreError>(Summary {
                currency: settings::currency(c)?,
                totals: usage::totals(c, &filter)?,
                by_day: usage::by_day(c, &filter, tz)?,
                by_model: usage::by_model(c, &filter)?,
                by_token: usage::by_token(c, &filter)?,
                by_user: everyone.then(|| usage::by_user(c, &filter)).transpose()?,
                by_channel: everyone.then(|| usage::by_channel(c, &filter)).transpose()?,
            })
        })
        .await?;
    Ok(summary)
}

#[derive(Serialize)]
pub(crate) struct Logs {
    currency: String,
    entries: Vec<LogEntry>,
}

pub(crate) async fn logs(state: &AppState, params: LogParams, scope: Scope) -> ApiResult<Logs> {
    let filter = UsageFilter {
        from: params.from.as_deref().map(usage::normalize_time).transpose()?,
        to: params.to.as_deref().map(usage::normalize_time).transpose()?,
        user_id: match scope {
            Scope::Mine(user_id) => Some(user_id),
            Scope::Everyone => params.user_id,
        },
        token_id: params.token_id,
        model: params.model.filter(|m| !m.is_empty()),
        outcome: params.outcome.filter(|o| !o.is_empty()),
    };
    let (before, limit) = (params.before, params.limit.unwrap_or(50));
    let mine = matches!(scope, Scope::Mine(_));
    let logs = state
        .db()
        .call(move |c| {
            let mut entries = usage::logs(c, &filter, before, limit)?;
            if mine {
                // 用的是哪个上游账号属于内部信息，使用者不需要知道
                entries.iter_mut().for_each(|entry| entry.channel = None);
            }
            Ok::<_, StoreError>(Logs { currency: settings::currency(c)?, entries })
        })
        .await?;
    Ok(logs)
}

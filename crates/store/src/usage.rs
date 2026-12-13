//! 用量明细：每次调用一行，写进 usage 表。网页上的统计和调用记录都从这里查。

use std::sync::Arc;

use billing::{UsageRecord, UsageSink};
use rusqlite::types::Value;
use rusqlite::{Connection, Row, params, params_from_iter};
use serde::Serialize;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::db::Database;
use crate::error::{Result, StoreError};

/// 把用量记录丢进 channel，由后台任务批量写进数据库，不阻塞请求。
///
/// 用的是无界 channel：写库跟不上时内存会涨。量大了以后换成有界 channel 加告警。
pub struct SqliteUsageSink {
    tx: mpsc::UnboundedSender<UsageRecord>,
}

impl SqliteUsageSink {
    /// 启动后台写入任务（单独一个数据库连接）。
    ///
    /// 所有 `SqliteUsageSink` 都被丢弃后，任务会写完剩下的记录再退出，可以 await 返回的句柄等它收尾。
    pub fn start(db: &Database) -> Result<(Arc<Self>, JoinHandle<()>)> {
        let conn = db.connect()?;
        let (tx, rx) = mpsc::unbounded_channel();
        let writer = tokio::task::spawn_blocking(move || write_loop(conn, rx));
        Ok((Arc::new(Self { tx }), writer))
    }
}

impl UsageSink for SqliteUsageSink {
    fn record(&self, record: UsageRecord) {
        tracing::info!(
            request_id = %record.request_id,
            owner = %record.owner,
            token = %record.token,
            model = %record.model,
            channel = record.channel.as_deref().unwrap_or("-"),
            outcome = ?record.outcome,
            attempts = record.attempts,
            prompt_tokens = record.prompt_tokens,
            completion_tokens = record.completion_tokens,
            estimated = record.estimated,
            cost = record.cost,
            latency_ms = record.latency_ms,
            "请求结束"
        );
        if self.tx.send(record).is_err() {
            tracing::error!("用量写入任务已经停止，这条记录丢失了");
        }
    }
}

fn write_loop(mut conn: Connection, mut rx: mpsc::UnboundedReceiver<UsageRecord>) {
    let mut batch = Vec::with_capacity(256);
    while let Some(record) = rx.blocking_recv() {
        batch.push(record);
        while batch.len() < 256 {
            match rx.try_recv() {
                Ok(record) => batch.push(record),
                Err(_) => break,
            }
        }
        if let Err(error) = insert_batch(&mut conn, &batch) {
            // 写库失败（比如磁盘满了）：把记录完整地打进日志，事后还能找回来
            for record in &batch {
                let json = serde_json::to_string(record).unwrap_or_default();
                tracing::error!(%error, record = %json, "用量记录写入数据库失败");
            }
        }
        batch.clear();
    }
}

fn insert_batch(conn: &mut Connection, records: &[UsageRecord]) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    for record in records {
        insert(&tx, record)?;
    }
    tx.commit()
}

pub(crate) fn insert(conn: &Connection, r: &UsageRecord) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare_cached(
        "INSERT INTO usage (ts, request_id, user_id, token_id, token, owner, team, model, channel, stream, outcome,
             http_status, prompt_tokens, completion_tokens, estimated, cost, attempts, latency_ms, ttft_ms, error)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
    )?;
    stmt.execute(params![
        r.ts,
        r.request_id,
        r.user_id,
        r.token_id,
        r.token,
        r.owner,
        r.team,
        r.model,
        r.channel,
        r.stream,
        r.outcome.as_str(),
        r.http_status,
        r.prompt_tokens,
        r.completion_tokens,
        r.estimated,
        r.cost,
        r.attempts,
        r.latency_ms,
        r.ttft_ms,
        r.error,
    ])?;
    Ok(())
}

/// 查询条件。时间是 RFC 3339 格式的 UTC 时间（先用 [`normalize_time`] 整理），`from` 含、`to` 不含。
#[derive(Debug, Clone, Default)]
pub struct UsageFilter {
    pub from: Option<String>,
    pub to: Option<String>,
    pub user_id: Option<i64>,
    pub token_id: Option<i64>,
    pub model: Option<String>,
    pub outcome: Option<String>,
}

impl UsageFilter {
    fn conditions(&self) -> Conditions {
        let mut conditions = Conditions::default();
        if let Some(from) = &self.from {
            conditions.push("usage.ts >= ?", Value::Text(from.clone()));
        }
        if let Some(to) = &self.to {
            conditions.push("usage.ts < ?", Value::Text(to.clone()));
        }
        if let Some(id) = self.user_id {
            conditions.push("usage.user_id = ?", Value::Integer(id));
        }
        if let Some(id) = self.token_id {
            conditions.push("usage.token_id = ?", Value::Integer(id));
        }
        if let Some(model) = &self.model {
            conditions.push("usage.model = ?", Value::Text(model.clone()));
        }
        if let Some(outcome) = &self.outcome {
            conditions.push("usage.outcome = ?", Value::Text(outcome.clone()));
        }
        conditions
    }
}

#[derive(Default)]
struct Conditions {
    clauses: Vec<&'static str>,
    values: Vec<Value>,
}

impl Conditions {
    fn push(&mut self, clause: &'static str, value: Value) {
        self.clauses.push(clause);
        self.values.push(value);
    }

    fn sql(&self) -> String {
        if self.clauses.is_empty() { String::new() } else { format!("WHERE {}", self.clauses.join(" AND ")) }
    }
}

/// 把网页传来的时间整理成和数据库里一样的格式（UTC、毫秒），这样可以直接比较字符串。
pub fn normalize_time(text: &str) -> Result<String> {
    let time = humantime::parse_rfc3339(text.trim())
        .map_err(|_| StoreError::invalid(format!("时间格式不对：{text}，要用 2026-01-31T16:00:00.000Z 这样的格式")))?;
    Ok(humantime::format_rfc3339_millis(time).to_string())
}

/// 一组请求的合计。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Totals {
    pub requests: u64,
    /// 上游出错，或者所有渠道都失败了
    pub failed: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cost: f64,
}

const TOTALS: &str = "COUNT(*), COALESCE(SUM(usage.outcome = 'upstream_error'), 0),
     COALESCE(SUM(usage.prompt_tokens), 0), COALESCE(SUM(usage.completion_tokens), 0),
     COALESCE(SUM(usage.cost), 0.0)";

fn totals_at(row: &Row<'_>, base: usize) -> rusqlite::Result<Totals> {
    Ok(Totals {
        requests: row.get(base)?,
        failed: row.get(base + 1)?,
        prompt_tokens: row.get(base + 2)?,
        completion_tokens: row.get(base + 3)?,
        cost: row.get(base + 4)?,
    })
}

/// 按某个维度（模型、渠道、使用者、令牌）分组的合计。
#[derive(Debug, Clone, Serialize)]
pub struct Group {
    pub key: String,
    pub label: String,
    #[serde(flatten)]
    pub totals: Totals,
}

/// 按天分组的合计。`day` 是本地日期，比如 2026-12-13。
#[derive(Debug, Clone, Serialize)]
pub struct Day {
    pub day: String,
    #[serde(flatten)]
    pub totals: Totals,
}

pub fn totals(conn: &Connection, filter: &UsageFilter) -> Result<Totals> {
    let conditions = filter.conditions();
    let sql = format!("SELECT {TOTALS} FROM usage {}", conditions.sql());
    Ok(conn.query_row(&sql, params_from_iter(conditions.values), |row| totals_at(row, 0))?)
}

/// 按天合计。`tz_offset_minutes` 是本地时间比 UTC 快多少分钟（北京时间是 480），按本地日期分组。
pub fn by_day(conn: &Connection, filter: &UsageFilter, tz_offset_minutes: i32) -> Result<Vec<Day>> {
    if !(-14 * 60..=14 * 60).contains(&tz_offset_minutes) {
        return Err(StoreError::invalid("时区不对"));
    }
    let conditions = filter.conditions();
    let sql = format!(
        "SELECT strftime('%Y-%m-%d', usage.ts, ?) AS day, {TOTALS} FROM usage {} GROUP BY day ORDER BY day",
        conditions.sql()
    );
    let mut values = vec![Value::Text(format!("{tz_offset_minutes:+} minutes"))];
    values.extend(conditions.values);
    let mut stmt = conn.prepare(&sql)?;
    let rows =
        stmt.query_map(params_from_iter(values), |row| Ok(Day { day: row.get(0)?, totals: totals_at(row, 1)? }))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn by_model(conn: &Connection, filter: &UsageFilter) -> Result<Vec<Group>> {
    grouped(conn, filter, "usage.model", "usage.model", "")
}

pub fn by_channel(conn: &Connection, filter: &UsageFilter) -> Result<Vec<Group>> {
    grouped(conn, filter, "IFNULL(usage.channel, '')", "IFNULL(usage.channel, '（没有渠道可用）')", "")
}

/// 记录属于谁：关联到账号的按账号算（改过名也是同一个人），没关联上的按当时记下的名字算。
const USER_KEY: &str = "CASE WHEN usage.user_id IS NULL THEN 'owner:' || usage.owner ELSE 'user:' || usage.user_id END";
/// 显示的名字：账号还在就显示现在的名字；删掉的账号和没关联上的旧记录显示当时记下的名字。
const USER_LABEL: &str = "COALESCE(NULLIF(users.display_name, ''), users.username, usage.owner)";

/// 按使用者合计。
pub fn by_user(conn: &Connection, filter: &UsageFilter) -> Result<Vec<Group>> {
    grouped(conn, filter, USER_KEY, USER_LABEL, "LEFT JOIN users ON users.id = usage.user_id")
}

/// 按令牌合计。令牌还在就显示现在的名字。
pub fn by_token(conn: &Connection, filter: &UsageFilter) -> Result<Vec<Group>> {
    grouped(
        conn,
        filter,
        "CASE WHEN usage.token_id IS NULL THEN 'name:' || usage.token ELSE 'token:' || usage.token_id END",
        "COALESCE(tokens.name, usage.token)",
        "LEFT JOIN tokens ON tokens.id = usage.token_id",
    )
}

/// 按费用从高到低排。`key` 和 `label` 是 SQL 表达式，只能传程序里写死的字符串。
fn grouped(conn: &Connection, filter: &UsageFilter, key: &str, label: &str, join: &str) -> Result<Vec<Group>> {
    let conditions = filter.conditions();
    let sql = format!(
        "SELECT {key} AS k, {label}, {TOTALS} FROM usage {join} {}
         GROUP BY k ORDER BY SUM(usage.cost) DESC, COUNT(*) DESC, k",
        conditions.sql()
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(conditions.values), |row| {
        Ok(Group { key: row.get(0)?, label: row.get(1)?, totals: totals_at(row, 2)? })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// 命令行 `ferroute usage` 用：按"使用者 + 模型"合计，按使用者、模型排序。
pub fn by_user_and_model(conn: &Connection, filter: &UsageFilter) -> Result<Vec<(String, String, Totals)>> {
    let conditions = filter.conditions();
    let sql = format!(
        "SELECT {USER_LABEL} AS who, usage.model, {TOTALS}
         FROM usage LEFT JOIN users ON users.id = usage.user_id {}
         GROUP BY {USER_KEY}, usage.model ORDER BY who, usage.model",
        conditions.sql()
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows =
        stmt.query_map(params_from_iter(conditions.values), |row| Ok((row.get(0)?, row.get(1)?, totals_at(row, 2)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// 一次调用的记录。
#[derive(Debug, Clone, Serialize)]
pub struct LogEntry {
    pub id: i64,
    pub ts: String,
    pub request_id: String,
    pub user_id: Option<i64>,
    pub owner: String,
    pub token: String,
    pub model: String,
    pub channel: Option<String>,
    pub stream: bool,
    pub outcome: String,
    pub http_status: u16,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub estimated: bool,
    pub cost: f64,
    pub attempts: u32,
    pub latency_ms: u64,
    pub ttft_ms: Option<u64>,
    pub error: Option<String>,
}

/// 最近的调用记录，新的在前。翻页时把上一页最后一条的 id 传给 `before_id`。
pub fn logs(conn: &Connection, filter: &UsageFilter, before_id: Option<i64>, limit: u32) -> Result<Vec<LogEntry>> {
    let mut conditions = filter.conditions();
    if let Some(id) = before_id {
        conditions.push("usage.id < ?", Value::Integer(id));
    }
    let sql = format!(
        "SELECT id, ts, request_id, user_id, owner, token, model, channel, stream, outcome, http_status,
                prompt_tokens, completion_tokens, estimated, cost, attempts, latency_ms, ttft_ms, error
         FROM usage {} ORDER BY usage.id DESC LIMIT ?",
        conditions.sql()
    );
    let mut values = conditions.values;
    values.push(Value::Integer(i64::from(limit.clamp(1, 500))));
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(values), |row| {
        Ok(LogEntry {
            id: row.get(0)?,
            ts: row.get(1)?,
            request_id: row.get(2)?,
            user_id: row.get(3)?,
            owner: row.get(4)?,
            token: row.get(5)?,
            model: row.get(6)?,
            channel: row.get(7)?,
            stream: row.get(8)?,
            outcome: row.get(9)?,
            http_status: row.get(10)?,
            prompt_tokens: row.get(11)?,
            completion_tokens: row.get(12)?,
            estimated: row.get(13)?,
            cost: row.get(14)?,
            attempts: row.get(15)?,
            latency_ms: row.get(16)?,
            ttft_ms: row.get(17)?,
            error: row.get(18)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use billing::Outcome;

    use super::*;
    use crate::db::test_support::temp_db;

    fn record(ts: &str, user_id: Option<i64>, owner: &str, model: &str, cost: f64, outcome: Outcome) -> UsageRecord {
        let mut r = UsageRecord::new("req".into(), "laptop".into(), owner.into(), None, model.into(), false);
        r.ts = ts.into();
        r.user_id = user_id;
        r.token_id = user_id.map(|id| id * 10);
        r.outcome = outcome;
        r.prompt_tokens = 100;
        r.completion_tokens = 10;
        r.cost = cost;
        r.channel = Some("ch".into());
        r
    }

    fn seed(c: &Connection) -> rusqlite::Result<()> {
        // 北京时间 12 月 13 日 07:30（UTC 12 日 23:30）、13 日 09:00、14 日 01:00
        for r in [
            record("2026-12-12T23:30:00.000Z", Some(1), "alice", "a/x", 1.0, Outcome::Ok),
            record("2026-12-13T01:00:00.000Z", Some(1), "alice", "a/y", 2.0, Outcome::UpstreamError),
            record("2026-12-13T17:00:00.000Z", Some(2), "bob", "a/x", 4.0, Outcome::Ok),
            record("2026-12-13T18:00:00.000Z", None, "legacy", "a/x", 8.0, Outcome::Ok),
        ] {
            insert(c, &r)?;
        }
        Ok(())
    }

    #[test]
    fn sums_and_groups_usage() {
        let (_dir, db) = temp_db();
        db.blocking(|c| {
            seed(c)?;
            let all = UsageFilter::default();
            let sum = totals(c, &all)?;
            assert_eq!((sum.requests, sum.failed, sum.prompt_tokens), (4, 1, 400));
            assert!((sum.cost - 15.0).abs() < 1e-9);

            let days = by_day(c, &all, 480)?;
            let days: Vec<(&str, u64)> = days.iter().map(|d| (d.day.as_str(), d.totals.requests)).collect();
            assert_eq!(days, [("2026-12-13", 2), ("2026-12-14", 2)], "按北京时间分天");
            assert_eq!(by_day(c, &all, 0)?.len(), 2, "按 UTC 分天：12 日 1 条，13 日 3 条");

            let users = by_user(c, &all)?;
            let users: Vec<&str> = users.iter().map(|g| g.label.as_str()).collect();
            assert_eq!(users, ["legacy", "bob", "alice"], "按费用从高到低");

            let models = by_model(c, &UsageFilter { user_id: Some(1), ..Default::default() })?;
            assert_eq!(models.len(), 2);
            let tokens = by_token(c, &all)?;
            assert_eq!(tokens.len(), 3);
            assert_eq!(by_channel(c, &all)?[0].label, "ch");

            let from = normalize_time("2026-12-13T00:00:00Z").unwrap();
            let to = normalize_time("2026-12-13T17:30:00.000Z").unwrap();
            let window = UsageFilter { from: Some(from), to: Some(to), ..Default::default() };
            assert_eq!(totals(c, &window)?.requests, 2, "from 含、to 不含");
            let failed = UsageFilter { outcome: Some("upstream_error".into()), ..Default::default() };
            assert_eq!(totals(c, &failed)?.requests, 1);
            assert_eq!(
                totals(c, &UsageFilter { model: Some("none".into()), ..Default::default() })?,
                Totals::default()
            );
            assert!(by_day(c, &all, 24 * 60).is_err());
            assert_eq!(by_user_and_model(c, &all)?.len(), 4);

            // 同一个账号的记录，当时记下的名字不一样（比如导入的旧记录），还是算一个人
            insert(c, &record("2026-12-14T02:00:00.000Z", Some(1), "爱丽丝", "a/x", 16.0, Outcome::Ok))?;
            let users = by_user(c, &all)?;
            assert_eq!(users.len(), 3);
            let rows = by_user_and_model(c, &all)?;
            let rows: Vec<(&str, &str, u64)> =
                rows.iter().map(|(who, m, t)| (who.as_str(), m.as_str(), t.requests)).collect();
            assert_eq!(rows.len(), 4, "{rows:?}");
            Ok(())
        })
        .unwrap();
        assert!(normalize_time("昨天").is_err());
    }

    #[test]
    fn pages_through_logs_newest_first() {
        let (_dir, db) = temp_db();
        db.blocking(|c| {
            seed(c)?;
            let page = logs(c, &UsageFilter::default(), None, 3)?;
            assert_eq!(page.len(), 3);
            assert_eq!(page[0].owner, "legacy");
            let rest = logs(c, &UsageFilter::default(), Some(page[2].id), 3)?;
            assert_eq!(rest.len(), 1);
            assert_eq!(rest[0].outcome, "ok");
            assert_eq!(rest[0].channel.as_deref(), Some("ch"));
            Ok(())
        })
        .unwrap();
    }

    #[tokio::test]
    async fn the_sink_writes_records_in_the_background() {
        let (_dir, db) = temp_db();
        let (sink, writer) = SqliteUsageSink::start(&db).unwrap();
        for i in 0..300 {
            sink.record(record("2026-12-13T01:00:00.000Z", Some(1), "alice", "a/x", f64::from(i), Outcome::Ok));
        }
        drop(sink);
        writer.await.unwrap();
        let count = db.call(|c| Ok(totals(c, &UsageFilter::default())?.requests)).await.unwrap();
        assert_eq!(count, 300, "停机时剩下的记录也要写完");
    }
}

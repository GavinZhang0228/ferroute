// 调用记录：每一次请求一行，可以按时间、模型、结果筛选。

import { Fragment, useEffect, useMemo, useState } from "react";
import { type LogEntry, type Logs, type ModelCatalog, type MyModels, type Outcome, type UserRow, api } from "../api";
import { dateTime, duration, int, money } from "../format";
import { LOG_RANGES, type RangeId, rangeFor } from "../range";
import { Empty, ErrorBanner, Loading, PageHeader, Segmented, Status, useLoad } from "../ui";

const PAGE = 50;

const OUTCOMES: { value: "" | Outcome; label: string }[] = [
  { value: "", label: "全部结果" },
  { value: "ok", label: "成功" },
  { value: "upstream_error", label: "出错" },
  { value: "client_disconnected", label: "客户端断开" },
];

export function LogsPage({ admin }: { admin: boolean }) {
  const [rangeId, setRangeId] = useState<RangeId>("7d");
  const [model, setModel] = useState("");
  const [outcome, setOutcome] = useState<"" | Outcome>("");
  const [userId, setUserId] = useState("");
  const [more, setMore] = useState<LogEntry[]>([]);
  const [loadingMore, setLoadingMore] = useState(false);
  const [moreError, setMoreError] = useState<string>();
  const [exhausted, setExhausted] = useState(false);
  const [open, setOpen] = useState<number | null>(null);

  const range = useMemo(() => rangeFor(rangeId), [rangeId]);
  const query = useMemo(() => {
    const params = new URLSearchParams({ from: range.from.toISOString(), to: range.to.toISOString(), limit: String(PAGE) });
    if (model) params.set("model", model);
    if (outcome) params.set("outcome", outcome);
    if (admin && userId) params.set("user_id", userId);
    return params;
  }, [range, model, outcome, userId, admin]);
  const endpoint = admin ? "/api/admin/logs" : "/api/me/logs";
  const logs = useLoad(() => api.get<Logs>(`${endpoint}?${query}`), [endpoint, query]);

  const models = useLoad(
    () =>
      admin
        ? api.get<ModelCatalog>("/api/admin/models").then((c) => c.models.map((m) => m.model))
        : api.get<MyModels>("/api/me/models").then((m) => m.models.map((x) => x.model)),
    [admin],
  );
  const users = useLoad(() => (admin ? api.get<UserRow[]>("/api/admin/users") : Promise.resolve([])), [admin]);

  // 筛选条件变了，之前"加载更多"拿到的就不算了
  useEffect(() => {
    setMore([]);
    setExhausted(false);
    setMoreError(undefined);
  }, [query]);

  const first = logs.data?.entries ?? [];
  const entries = [...first, ...more];
  const currency = logs.data?.currency ?? "¥";
  const hasMore = !exhausted && first.length === PAGE;

  const loadMore = async () => {
    const last = entries[entries.length - 1];
    if (!last) return;
    setLoadingMore(true);
    setMoreError(undefined);
    try {
      const params = new URLSearchParams(query);
      params.set("before", String(last.id));
      const page = await api.get<Logs>(`${endpoint}?${params}`);
      setMore((list) => [...list, ...page.entries]);
      if (page.entries.length < PAGE) setExhausted(true);
    } catch (error) {
      setMoreError(error instanceof Error ? error.message : String(error));
    } finally {
      setLoadingMore(false);
    }
  };

  const columns = admin ? 10 : 8;
  return (
    <>
      <PageHeader title={admin ? "调用日志" : "调用记录"}>
        {admin ? "所有人的每一次调用，最新的在前。" : "你的每一次调用，最新的在前。点一行看详情。"}
      </PageHeader>

      <div className="filters">
        <Segmented
          label="时间范围"
          value={rangeId}
          choices={LOG_RANGES.map((id) => ({ value: id, label: rangeFor(id).label }))}
          onChange={setRangeId}
        />
        {admin && (
          <label className="select-filter">
            <span>使用者</span>
            <select value={userId} onChange={(e) => setUserId(e.target.value)}>
              <option value="">所有人</option>
              {users.data?.map((user) => (
                <option key={user.id} value={user.id}>
                  {user.display_name || user.username}
                </option>
              ))}
            </select>
          </label>
        )}
        <label className="select-filter">
          <span>模型</span>
          <select value={model} onChange={(e) => setModel(e.target.value)}>
            <option value="">全部模型</option>
            {models.data?.map((m) => (
              <option key={m} value={m}>
                {m}
              </option>
            ))}
          </select>
        </label>
        <label className="select-filter">
          <span>结果</span>
          <select value={outcome} onChange={(e) => setOutcome(e.target.value as "" | Outcome)}>
            {OUTCOMES.map((o) => (
              <option key={o.value} value={o.value}>
                {o.label}
              </option>
            ))}
          </select>
        </label>
      </div>

      {logs.error && <ErrorBanner onRetry={logs.reload}>{logs.error}</ErrorBanner>}
      {!logs.data && logs.loading && <Loading />}
      {logs.data && entries.length === 0 && (
        <Empty title="没有符合条件的调用">换一个时间范围，或者去掉模型和结果的筛选试试。</Empty>
      )}
      {entries.length > 0 && (
        <div className={logs.loading ? "sheet table-wrap is-refreshing" : "sheet table-wrap"}>
          <table className="table logs-table">
            <thead>
              <tr>
                <th>时间</th>
                {admin && <th>使用者</th>}
                <th>令牌</th>
                <th>模型</th>
                {admin && <th className="hide-sm">渠道</th>}
                <th>结果</th>
                <th className="num">输入</th>
                <th className="num">输出</th>
                <th className="num">花费</th>
                <th className="num hide-sm">耗时</th>
              </tr>
            </thead>
            <tbody>
              {entries.map((entry) => (
                <Fragment key={entry.id}>
                  <tr
                    className={open === entry.id ? "is-open" : undefined}
                    onClick={() => setOpen((o) => (o === entry.id ? null : entry.id))}
                  >
                    <td className="nowrap">
                      <button
                        type="button"
                        className="row-toggle"
                        aria-expanded={open === entry.id}
                        onClick={(event) => {
                          event.stopPropagation();
                          setOpen((o) => (o === entry.id ? null : entry.id));
                        }}
                      >
                        {dateTime(entry.ts)}
                      </button>
                    </td>
                    {admin && <td>{entry.owner}</td>}
                    <td>{entry.token}</td>
                    <td>
                      <code className="model-name">{entry.model}</code>
                    </td>
                    {admin && <td className="hide-sm">{entry.channel ?? "—"}</td>}
                    <td>
                      <OutcomeStatus entry={entry} />
                    </td>
                    <td className="num">
                      {entry.estimated && <span title="上游没有报用量，这是估算的">≈</span>}
                      {int(entry.prompt_tokens)}
                    </td>
                    <td className="num">
                      {entry.estimated && <span title="上游没有报用量，这是估算的">≈</span>}
                      {int(entry.completion_tokens)}
                    </td>
                    <td className="num">{money(entry.cost, currency)}</td>
                    <td className="num hide-sm">{duration(entry.latency_ms)}</td>
                  </tr>
                  {open === entry.id && (
                    <tr className="log-detail">
                      <td colSpan={columns}>
                        <LogDetail entry={entry} admin={admin} />
                      </td>
                    </tr>
                  )}
                </Fragment>
              ))}
            </tbody>
          </table>
          {moreError && <ErrorBanner>{moreError}</ErrorBanner>}
          {hasMore && (
            <button type="button" className="button table-more" disabled={loadingMore} onClick={loadMore}>
              {loadingMore ? "正在读取……" : "加载更早的记录"}
            </button>
          )}
        </div>
      )}
    </>
  );
}

function OutcomeStatus({ entry }: { entry: LogEntry }) {
  switch (entry.outcome) {
    case "ok":
      return <Status tone="ok">成功</Status>;
    case "client_disconnected":
      return <Status tone="warn">客户端断开</Status>;
    default:
      return <Status tone="bad">出错{entry.http_status ? ` ${entry.http_status}` : ""}</Status>;
  }
}

function LogDetail({ entry, admin }: { entry: LogEntry; admin: boolean }) {
  return (
    <dl className="detail-grid">
      <div>
        <dt>请求 ID</dt>
        <dd>
          <code>{entry.request_id}</code>
        </dd>
      </div>
      <div>
        <dt>方式</dt>
        <dd>{entry.stream ? "流式输出" : "一次返回"}</dd>
      </div>
      <div>
        <dt>HTTP 状态</dt>
        <dd>{entry.http_status || "—"}</dd>
      </div>
      <div>
        <dt>总耗时</dt>
        <dd>{duration(entry.latency_ms)}</dd>
      </div>
      {entry.ttft_ms !== null && (
        <div>
          <dt>首个字用时</dt>
          <dd>{duration(entry.ttft_ms)}</dd>
        </div>
      )}
      {admin && (
        <div>
          <dt>尝试渠道</dt>
          <dd>
            {entry.attempts} 次{entry.channel ? `，最后用的是 ${entry.channel}` : ""}
          </dd>
        </div>
      )}
      {entry.estimated && (
        <div>
          <dt>Token 数</dt>
          <dd>上游没有报用量，这是网关估算的</dd>
        </div>
      )}
      {entry.error && (
        <div className="detail-wide">
          <dt>错误</dt>
          <dd className="detail-error">{entry.error}</dd>
        </div>
      )}
    </dl>
  );
}

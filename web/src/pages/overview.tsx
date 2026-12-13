// 概览：个人页看自己的用量，管理页看所有人的（可以按人筛选）。

import { useMemo, useState } from "react";
import { api, type Group, type Summary, type Totals, type UserRow } from "../api";
import { DailyChart, DailyTable, METRIC_CHOICES, type Metric, ShareTable } from "../charts";
import { compact, int, money } from "../format";
import { type RangeId, SUMMARY_RANGES, rangeFor, rangeQuery } from "../range";
import { Link } from "../router";
import { Empty, ErrorBanner, Loading, PageHeader, Segmented, useLoad } from "../ui";

type Breakdown = "by_user" | "by_model" | "by_channel" | "by_token";

const BREAKDOWNS: Record<Breakdown, { label: string; header: string }> = {
  by_user: { label: "按使用者", header: "使用者" },
  by_model: { label: "按模型", header: "模型" },
  by_channel: { label: "按渠道", header: "渠道" },
  by_token: { label: "按令牌", header: "令牌" },
};

export function OverviewPage({ admin }: { admin: boolean }) {
  const [rangeId, setRangeId] = useState<RangeId>("month");
  const [userId, setUserId] = useState("");
  const [metric, setMetric] = useState<Metric>("cost");
  const [breakdown, setBreakdown] = useState<Breakdown>(admin ? "by_user" : "by_model");
  const [asTable, setAsTable] = useState(false);

  // 跨过零点后重新算范围：按天的刻度跟着走
  const range = useMemo(() => rangeFor(rangeId), [rangeId]);
  const summary = useLoad(() => {
    const query = rangeQuery(range);
    if (admin && userId) query.set("user_id", userId);
    return api.get<Summary>(`/api/${admin ? "admin" : "me"}/usage?${query}`);
  }, [admin, range, userId]);
  const users = useLoad(() => (admin ? api.get<UserRow[]>("/api/admin/users") : Promise.resolve([])), [admin]);

  const byDay = useMemo(() => {
    const map = new Map<string, Totals>();
    for (const day of summary.data?.by_day ?? []) map.set(day.day, day);
    return map;
  }, [summary.data]);

  const data = summary.data;
  const breakdowns = (admin ? ["by_user", "by_model", "by_channel", "by_token"] : ["by_model", "by_token"]) as Breakdown[];
  const groups: Group[] = (data && data[breakdown]) ?? [];
  const who = admin && userId ? users.data?.find((u) => String(u.id) === userId) : undefined;

  return (
    <>
      <PageHeader title={admin ? "总览" : "概览"}>
        {admin ? "所有人通过网关调用模型的情况。" : "你通过网关调用模型的情况。"}
      </PageHeader>

      <div className="filters">
        <Segmented
          label="时间范围"
          value={rangeId}
          choices={SUMMARY_RANGES.map((id) => ({ value: id, label: rangeFor(id).label }))}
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
      </div>

      {summary.error && <ErrorBanner onRetry={summary.reload}>{summary.error}</ErrorBanner>}
      {!data && summary.loading && <Loading />}

      {data && (
        <div className={summary.loading ? "is-refreshing" : undefined}>
          <section className="reading" aria-label="合计">
            <p className="reading-figure">
              <Money value={data.totals.cost} currency={data.currency} />
            </p>
            <p className="reading-caption">
              {who ? `${who.display_name || who.username}${range.noun}的花费` : `${range.noun}的花费`}
              {data.totals.requests > 0 ? `，来自 ${int(data.totals.requests)} 次请求` : ""}
            </p>
            <dl className="reading-stats">
              <div>
                <dt>输入</dt>
                <dd>
                  {compact(data.totals.prompt_tokens)}
                  <span className="unit">token</span>
                </dd>
              </div>
              <div>
                <dt>输出</dt>
                <dd>
                  {compact(data.totals.completion_tokens)}
                  <span className="unit">token</span>
                </dd>
              </div>
              <div>
                <dt>失败</dt>
                <dd>
                  {int(data.totals.failed)}
                  <span className="unit">次</span>
                </dd>
              </div>
            </dl>
          </section>

          {data.totals.requests === 0 ? (
            <Empty title={`${range.noun}还没有调用记录`}>
              {admin ? (
                "有人用令牌调用以后，这里会按天、按人、按模型汇总。"
              ) : (
                <>
                  先到 <Link to="/tokens">令牌</Link> 页新建一个令牌，再照 <Link to="/models">模型</Link>{" "}
                  页的示例接入。
                </>
              )}
            </Empty>
          ) : (
            <>
              <section className="section">
                <div className="section-bar">
                  <h2>每天的用量</h2>
                  <div className="section-tools">
                    {!asTable && (
                      <Segmented label="图表显示" value={metric} choices={METRIC_CHOICES} onChange={setMetric} />
                    )}
                    <button type="button" className="link-button" onClick={() => setAsTable((t) => !t)}>
                      {asTable ? "看图表" : "看表格"}
                    </button>
                  </div>
                </div>
                {asTable ? (
                  <DailyTable days={range.days} data={byDay} currency={data.currency} />
                ) : (
                  <DailyChart
                    days={range.days}
                    data={byDay}
                    metric={metric}
                    currency={data.currency}
                    dim={summary.loading}
                  />
                )}
              </section>

              <section className="section">
                <div className="section-bar">
                  <h2>分开来看</h2>
                  <Segmented
                    label="分组方式"
                    value={breakdown}
                    choices={breakdowns.map((b) => ({ value: b, label: BREAKDOWNS[b].label }))}
                    onChange={setBreakdown}
                  />
                </div>
                <ShareTable
                  key={breakdown}
                  groups={groups}
                  currency={data.currency}
                  nameHeader={BREAKDOWNS[breakdown].header}
                />
              </section>
            </>
          )}
        </div>
      )}
    </>
  );
}

/** 大号金额：货币符号小一号。 */
function Money({ value, currency }: { value: number; currency: string }) {
  const text = money(value, currency);
  const number = text.slice(currency.length);
  return (
    <>
      <span className="reading-currency">{currency}</span>
      {number}
    </>
  );
}

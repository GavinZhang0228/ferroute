// 图表：每天的用量柱状图（像仪表上的刻度），以及带占比条的分组表。

import { type KeyboardEvent, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { Group, Totals } from "./api";
import { compact, int, longDay, money, percent } from "./format";
import { dayKey } from "./range";

export type Metric = "cost" | "tokens" | "requests";

export const METRIC_CHOICES: { value: Metric; label: string }[] = [
  { value: "cost", label: "花费" },
  { value: "tokens", label: "Token" },
  { value: "requests", label: "请求" },
];

export function metricValue(totals: Totals, metric: Metric): number {
  switch (metric) {
    case "cost":
      return totals.cost;
    case "tokens":
      return totals.prompt_tokens + totals.completion_tokens;
    case "requests":
      return totals.requests;
  }
}

function formatMetric(value: number, metric: Metric, currency: string): string {
  switch (metric) {
    case "cost":
      return money(value, currency);
    case "tokens":
      return `${compact(value)} token`;
    case "requests":
      return `${int(value)} 次`;
  }
}

function formatTick(value: number, metric: Metric, currency: string): string {
  if (metric !== "cost") return compact(value);
  if (value === 0) return `${currency}0`;
  const digits = value < 0.1 ? 3 : value < 1 ? 2 : value < 10 ? 1 : 0;
  return `${currency}${value >= 10_000 ? compact(value) : value.toLocaleString("zh-CN", { maximumFractionDigits: digits })}`;
}

/** 坐标轴的刻度：1、2、2.5、5 乘 10 的幂，大约 4 格。 */
function niceTicks(max: number): number[] {
  if (max <= 0) return [0, 1];
  const rough = max / 4;
  const power = 10 ** Math.floor(Math.log10(rough));
  const step = [1, 2, 2.5, 5, 10].map((m) => m * power).find((s) => s >= rough) ?? 10 * power;
  const ticks: number[] = [];
  for (let value = 0; value < max + step * 0.999; value += step) ticks.push(Number(value.toPrecision(12)));
  return ticks;
}

const EMPTY: Totals = { requests: 0, failed: 0, prompt_tokens: 0, completion_tokens: 0, cost: 0 };

const PLOT_HEIGHT = 168;
const TOP = 24; // 给最高那根柱子上的数字留位置
const AXIS_BAND = 40; // 刻度、日期和"今天"
const LEFT = 56;
const RIGHT = 8;

export function DailyChart({
  days,
  data,
  metric,
  currency,
  dim,
}: {
  days: Date[];
  data: Map<string, Totals>;
  metric: Metric;
  currency: string;
  dim?: boolean;
}) {
  const box = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(720);
  const [active, setActive] = useState<number | null>(null);

  useLayoutEffect(() => {
    const element = box.current;
    if (!element) return;
    const observer = new ResizeObserver(([entry]) => setWidth(Math.max(280, Math.floor(entry.contentRect.width))));
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  const todayKey = dayKey(new Date());
  const points = useMemo(
    () =>
      days.map((day) => {
        const key = dayKey(day);
        const totals = data.get(key) ?? EMPTY;
        return { day, key, totals, value: metricValue(totals, metric), future: key > todayKey };
      }),
    [days, data, metric, todayKey],
  );

  const max = Math.max(0, ...points.map((p) => p.value));
  const ticks = niceTicks(max);
  const top = ticks[ticks.length - 1];
  const plotWidth = width - LEFT - RIGHT;
  const slot = plotWidth / Math.max(1, points.length);
  const barWidth = Math.max(2, Math.min(24, slot * 0.62));
  const base = TOP + PLOT_HEIGHT;
  const height = base + AXIS_BAND;
  const x = (i: number) => LEFT + i * slot + slot / 2;
  const y = (value: number) => base - (value / top) * PLOT_HEIGHT;
  const peak = max > 0 ? points.findIndex((p) => p.value === max) : -1;
  const todayIndex = points.findIndex((p) => p.key === todayKey);
  const labels = axisLabels(points.map((p) => p.day), plotWidth, todayIndex, x);
  const lastPast = points.reduce((last, p, i) => (p.future ? last : i), -1);
  const current = active === null ? null : points[active];

  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (lastPast < 0) return;
    const at = active ?? lastPast;
    const next =
      event.key === "ArrowLeft"
        ? Math.max(0, at - 1)
        : event.key === "ArrowRight"
          ? Math.min(lastPast, at + 1)
          : event.key === "Home"
            ? 0
            : event.key === "End"
              ? lastPast
              : null;
    if (next === null) return;
    event.preventDefault();
    setActive(next);
  };

  const metricName = METRIC_CHOICES.find((c) => c.value === metric)?.label ?? "";
  return (
    <div
      ref={box}
      className={dim ? "daily-chart is-dim" : "daily-chart"}
      tabIndex={0}
      role="group"
      aria-label={`每天的${metricName}。用左右方向键逐天查看，具体数字也可以切换成表格查看`}
      onKeyDown={onKeyDown}
      onFocus={() => setActive((a) => a ?? (lastPast >= 0 ? lastPast : null))}
      onBlur={() => setActive(null)}
      onPointerLeave={() => setActive(null)}
    >
      <svg width={width} height={height} role="presentation">
        {ticks.slice(1).map((tick) => (
          <line key={tick} className="chart-grid" x1={LEFT} x2={width - RIGHT} y1={y(tick)} y2={y(tick)} />
        ))}
        {ticks.map((tick) => (
          <text key={tick} className="chart-tick" x={LEFT - 10} y={y(tick)} dy="0.32em" textAnchor="end">
            {formatTick(tick, metric, currency)}
          </text>
        ))}
        {active !== null && (
          <rect className="chart-hover-wash" x={LEFT + active * slot} y={TOP - 8} width={slot} height={PLOT_HEIGHT + 8} />
        )}
        {points.map((point, i) => {
          if (point.value <= 0) return null;
          const h = Math.max(1.5, base - y(point.value));
          return (
            <path
              key={point.key}
              className={i === active ? "chart-bar is-active" : "chart-bar"}
              d={barPath(x(i) - barWidth / 2, base - h, barWidth, h)}
            />
          );
        })}
        <line className="chart-baseline" x1={LEFT} x2={width - RIGHT} y1={base + 0.5} y2={base + 0.5} />
        {points.map((point, i) => {
          const labeled = labels.has(i);
          const isToday = i === todayIndex;
          return (
            <line
              key={point.key}
              className={isToday ? "chart-day-tick is-today" : point.future ? "chart-day-tick is-future" : "chart-day-tick"}
              x1={x(i)}
              x2={x(i)}
              y1={base + 1}
              y2={base + (isToday ? 11 : labeled ? 7 : 4)}
            />
          );
        })}
        {[...labels].map(([i, text]) => (
          <text
            key={i}
            className={i === todayIndex ? "chart-day-label is-today" : "chart-day-label"}
            x={x(i)}
            y={base + 26}
            textAnchor="middle"
          >
            {text}
          </text>
        ))}
        {peak >= 0 && (
          <text className="chart-peak" x={clamp(x(peak), LEFT + 24, width - RIGHT - 24)} y={y(max) - 8} textAnchor="middle">
            {formatMetric(max, metric, currency)}
          </text>
        )}
        {points.map((point, i) =>
          point.future ? null : (
            <rect
              key={point.key}
              className="chart-hit"
              x={LEFT + i * slot}
              y={TOP - 8}
              width={slot}
              height={PLOT_HEIGHT + AXIS_BAND}
              onPointerEnter={() => setActive(i)}
              onPointerDown={() => setActive(i)}
            />
          ),
        )}
      </svg>
      {current && active !== null && (
        <ChartTooltip
          left={x(active)}
          top={y(current.value)}
          width={width}
          day={current.day}
          totals={current.totals}
          metric={metric}
          currency={currency}
        />
      )}
    </div>
  );
}

function ChartTooltip({
  left,
  top,
  width,
  day,
  totals,
  metric,
  currency,
}: {
  left: number;
  top: number;
  width: number;
  day: Date;
  totals: Totals;
  metric: Metric;
  currency: string;
}) {
  const tooltipWidth = 200;
  const placeLeft = left + 14 + tooltipWidth > width;
  const style = {
    left: placeLeft ? Math.max(0, left - 14 - tooltipWidth) : left + 14,
    top: Math.max(0, Math.min(top - 20, TOP + PLOT_HEIGHT - 120)),
    width: tooltipWidth,
  };
  return (
    <div className="chart-tooltip" style={style} aria-live="polite">
      <p className="chart-tooltip-day">{longDay(day)}</p>
      <p className="chart-tooltip-value">{formatMetric(metricValue(totals, metric), metric, currency)}</p>
      <dl>
        {metric !== "requests" && (
          <div>
            <dt>请求</dt>
            <dd>{int(totals.requests)} 次</dd>
          </div>
        )}
        {totals.failed > 0 && (
          <div>
            <dt>失败</dt>
            <dd>{int(totals.failed)} 次</dd>
          </div>
        )}
        <div>
          <dt>输入</dt>
          <dd>{compact(totals.prompt_tokens)} token</dd>
        </div>
        <div>
          <dt>输出</dt>
          <dd>{compact(totals.completion_tokens)} token</dd>
        </div>
        {metric !== "cost" && (
          <div>
            <dt>花费</dt>
            <dd>{money(totals.cost, currency)}</dd>
          </div>
        )}
      </dl>
    </div>
  );
}

/** 柱子：顶端圆角，底边方的，从基线长出来。 */
function barPath(x: number, y: number, w: number, h: number): string {
  const r = Math.min(4, w / 2, h);
  return `M${x},${y + h}V${y + r}Q${x},${y} ${x + r},${y}H${x + w - r}Q${x + w},${y} ${x + w},${y + r}V${y + h}Z`;
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

/**
 * 横轴上标哪几天。整月的范围标 1、5、10……；滚动的范围从今天往回每隔几天标一个。
 * 今天写"今天"，离它太近的标签让开。
 */
function axisLabels(days: Date[], plotWidth: number, todayIndex: number, x: (i: number) => number): Map<number, string> {
  const labels = new Map<number, string>();
  if (days.length === 0) return labels;
  const minGap = 40;
  const capacity = Math.max(2, Math.floor(plotWidth / minGap));
  const sameMonth = days.every((d) => d.getMonth() === days[0].getMonth());
  const text = (i: number) => {
    const day = days[i];
    const first = i === 0 || day.getDate() === 1;
    return first ? `${day.getMonth() + 1}/${day.getDate()}` : String(day.getDate());
  };
  const candidates: number[] = [];
  if (days.length <= capacity) {
    days.forEach((_, i) => candidates.push(i));
  } else if (sameMonth) {
    const every = capacity >= 8 ? 5 : 10;
    days.forEach((day, i) => {
      if (day.getDate() === 1 || day.getDate() % every === 0) candidates.push(i);
    });
  } else {
    const step = Math.ceil(days.length / capacity);
    const anchor = todayIndex >= 0 ? todayIndex : days.length - 1;
    days.forEach((_, i) => {
      if ((anchor - i) % step === 0) candidates.push(i);
    });
  }
  for (const i of candidates) {
    if (todayIndex >= 0 && i !== todayIndex && Math.abs(x(i) - x(todayIndex)) < minGap) continue;
    labels.set(i, text(i));
  }
  if (todayIndex >= 0) labels.set(todayIndex, "今天");
  return labels;
}

/** 图表的表格形式：读屏软件和想看具体数字的人用。 */
export function DailyTable({ days, data, currency }: { days: Date[]; data: Map<string, Totals>; currency: string }) {
  const todayKey = dayKey(new Date());
  const rows = days.filter((day) => dayKey(day) <= todayKey).reverse();
  return (
    <div className="table-wrap">
      <table className="table">
        <thead>
          <tr>
            <th>日期</th>
            <th className="num">请求</th>
            <th className="num">失败</th>
            <th className="num">输入 token</th>
            <th className="num">输出 token</th>
            <th className="num">花费</th>
          </tr>
        </thead>
        <tbody>
          {rows.map((day) => {
            const totals = data.get(dayKey(day)) ?? EMPTY;
            return (
              <tr key={dayKey(day)}>
                <td>{longDay(day)}</td>
                <td className="num">{int(totals.requests)}</td>
                <td className="num">{int(totals.failed)}</td>
                <td className="num">{int(totals.prompt_tokens)}</td>
                <td className="num">{int(totals.completion_tokens)}</td>
                <td className="num">{money(totals.cost, currency)}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

/** 分组合计表：每一行带一根占比条，按花费从高到低。 */
export function ShareTable({
  groups,
  currency,
  nameHeader,
  limit = 10,
}: {
  groups: Group[];
  currency: string;
  nameHeader: string;
  limit?: number;
}) {
  const [expanded, setExpanded] = useState(false);
  const totalCost = groups.reduce((sum, g) => sum + g.cost, 0);
  const totalRequests = groups.reduce((sum, g) => sum + g.requests, 0);
  // 都没设价格时按请求数算占比
  const byCost = totalCost > 0;
  const share = (g: Group) => (byCost ? g.cost / totalCost : totalRequests > 0 ? g.requests / totalRequests : 0);
  const shown = expanded ? groups : groups.slice(0, limit);
  return (
    <div className="table-wrap">
      <table className="table share-table">
        <thead>
          <tr>
            <th>{nameHeader}</th>
            <th className="num">请求</th>
            <th className="num hide-sm">输入 token</th>
            <th className="num hide-sm">输出 token</th>
            <th className="num">花费</th>
            <th className="share-col">{byCost ? "花费占比" : "请求占比"}</th>
          </tr>
        </thead>
        <tbody>
          {shown.map((group) => {
            const value = share(group);
            return (
              <tr key={group.key}>
                <td className="share-name">{group.label || "（未知）"}</td>
                <td className="num">
                  {int(group.requests)}
                  {group.failed > 0 && <span className="cell-note">失败 {int(group.failed)}</span>}
                </td>
                <td className="num hide-sm">{compact(group.prompt_tokens)}</td>
                <td className="num hide-sm">{compact(group.completion_tokens)}</td>
                <td className="num">{money(group.cost, currency)}</td>
                <td className="share-col">
                  <span className="meter" aria-hidden="true">
                    <span className="meter-fill" style={{ width: `${Math.max(value > 0 ? 1.5 : 0, value * 100)}%` }} />
                  </span>
                  <span className="meter-text">{percent(value)}</span>
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
      {groups.length > limit && (
        <button type="button" className="link-button table-more" onClick={() => setExpanded((e) => !e)}>
          {expanded ? "收起" : `显示全部 ${groups.length} 项`}
        </button>
      )}
    </div>
  );
}

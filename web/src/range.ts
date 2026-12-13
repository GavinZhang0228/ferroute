// 时间范围：按本地日期算起止，转成网关要的 UTC 时间。

export type RangeId = "today" | "month" | "last-month" | "7d" | "30d" | "90d";

export interface Range {
  id: RangeId;
  /** 按钮上的字 */
  label: string;
  /** 放在金额后面："本月花费" */
  noun: string;
  from: Date;
  /** 不含 */
  to: Date;
  /** 图表横轴上的每一天（本地零点）。本月会一直排到月底，还没到的日子没有柱子 */
  days: Date[];
}

export const SUMMARY_RANGES: RangeId[] = ["month", "last-month", "7d", "30d", "90d"];
export const LOG_RANGES: RangeId[] = ["today", "7d", "30d", "90d"];

const LABELS: Record<RangeId, [string, string]> = {
  today: ["今天", "今天"],
  month: ["本月", "本月"],
  "last-month": ["上个月", "上个月"],
  "7d": ["近 7 天", "近 7 天"],
  "30d": ["近 30 天", "近 30 天"],
  "90d": ["近 90 天", "近 90 天"],
};

function startOfDay(date: Date): Date {
  const copy = new Date(date);
  copy.setHours(0, 0, 0, 0);
  return copy;
}

function addDays(date: Date, days: number): Date {
  const copy = new Date(date);
  copy.setDate(copy.getDate() + days);
  return copy;
}

function daysBetween(from: Date, to: Date): Date[] {
  const days: Date[] = [];
  for (let day = startOfDay(from); day < to; day = addDays(day, 1)) days.push(day);
  return days;
}

export function rangeFor(id: RangeId, now = new Date()): Range {
  const today = startOfDay(now);
  const tomorrow = addDays(today, 1);
  const [label, noun] = LABELS[id];
  const make = (from: Date, to: Date, axisEnd = to): Range => ({
    id,
    label,
    noun,
    from,
    to,
    days: daysBetween(from, axisEnd),
  });
  switch (id) {
    case "today":
      return make(today, tomorrow);
    case "month": {
      const first = new Date(today.getFullYear(), today.getMonth(), 1);
      const next = new Date(today.getFullYear(), today.getMonth() + 1, 1);
      return make(first, next);
    }
    case "last-month": {
      const first = new Date(today.getFullYear(), today.getMonth() - 1, 1);
      const end = new Date(today.getFullYear(), today.getMonth(), 1);
      return make(first, end);
    }
    case "7d":
      return make(addDays(today, -6), tomorrow);
    case "30d":
      return make(addDays(today, -29), tomorrow);
    case "90d":
      return make(addDays(today, -89), tomorrow);
  }
}

/** 本地日期的 YYYY-MM-DD，和网关按天汇总时的写法一样。 */
export function dayKey(date: Date): string {
  return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`;
}

/** 本地时区比 UTC 快多少分钟（北京时间是 480）。 */
export function tzOffsetMinutes(): number {
  return -new Date().getTimezoneOffset();
}

export function rangeQuery(range: Range): URLSearchParams {
  return new URLSearchParams({
    from: range.from.toISOString(),
    to: range.to.toISOString(),
    tz: String(tzOffsetMinutes()),
  });
}

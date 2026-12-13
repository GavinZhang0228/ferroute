// 数字、金额和时间的显示格式。

const integer = new Intl.NumberFormat("zh-CN", { maximumFractionDigits: 0 });
const compactFormat = new Intl.NumberFormat("zh-CN", { notation: "compact", maximumFractionDigits: 1 });

/** 1,284 */
export function int(value: number): string {
  return integer.format(value);
}

/** 一万以内写全，往上用"万""亿"：9,800、12.8万、3.4亿 */
export function compact(value: number): string {
  return Math.abs(value) < 10_000 ? integer.format(value) : compactFormat.format(value);
}

/** 金额。不到 1 元时多留两位小数，免得小额调用都显示成 0.00。 */
export function money(value: number, currency: string): string {
  const abs = Math.abs(value);
  const digits = abs === 0 || abs >= 1 ? 2 : 4;
  const text = value.toLocaleString("zh-CN", { minimumFractionDigits: digits, maximumFractionDigits: digits });
  return `${currency}${text}`;
}

/** 单价（每百万 token），去掉没用的零：2、0.8、27.5 */
export function price(value: number, currency: string): string {
  return `${currency}${value.toLocaleString("zh-CN", { maximumFractionDigits: 4 })}`;
}

export function percent(share: number): string {
  if (share > 0 && share < 0.001) return "<0.1%";
  return `${(share * 100).toLocaleString("zh-CN", { maximumFractionDigits: 1 })}%`;
}

/** 毫秒：850 毫秒、1.2 秒、2 分 5 秒 */
export function duration(ms: number): string {
  if (ms < 1000) return `${ms} 毫秒`;
  const seconds = ms / 1000;
  if (seconds < 60) return `${seconds.toLocaleString("zh-CN", { maximumFractionDigits: 1 })} 秒`;
  const minutes = Math.floor(seconds / 60);
  return `${minutes} 分 ${Math.round(seconds - minutes * 60)} 秒`;
}

const pad = (n: number) => String(n).padStart(2, "0");

/** 日志里的时间：今年的不写年份。12-13 14:05:32 */
export function dateTime(ts: string): string {
  const date = new Date(ts);
  if (Number.isNaN(date.getTime())) return ts;
  const time = `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
  const day = `${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
  return date.getFullYear() === new Date().getFullYear() ? `${day} ${time}` : `${date.getFullYear()}-${day} ${time}`;
}

/** 2026-12-13 */
export function date(ts: string): string {
  const value = new Date(ts);
  if (Number.isNaN(value.getTime())) return ts;
  return `${value.getFullYear()}-${pad(value.getMonth() + 1)}-${pad(value.getDate())}`;
}

/** 多久以前：刚刚、5 分钟前、3 小时前、昨天、12-01 */
export function ago(ts: string | null): string {
  if (!ts) return "还没用过";
  const value = new Date(ts);
  const seconds = (Date.now() - value.getTime()) / 1000;
  if (seconds < 60) return "刚刚";
  if (seconds < 3600) return `${Math.floor(seconds / 60)} 分钟前`;
  const today = new Date();
  today.setHours(0, 0, 0, 0);
  if (value >= today) return `${Math.floor(seconds / 3600)} 小时前`;
  const yesterday = new Date(today);
  yesterday.setDate(today.getDate() - 1);
  if (value >= yesterday) return "昨天";
  return date(ts);
}

const weekdays = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];

/** 12月13日 周日 */
export function longDay(day: Date): string {
  return `${day.getMonth() + 1}月${day.getDate()}日 ${weekdays[day.getDay()]}`;
}

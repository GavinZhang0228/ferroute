// 网关控制台接口（/api）的类型和请求函数。字段和 crates/store、apps/ferroute/src/console 里的一致。

export type Role = "admin" | "user";

export interface User {
  id: number;
  username: string;
  display_name: string;
  team: string | null;
  role: Role;
  /** 允许调用的模型，["*"] 表示全部 */
  models: string[];
  enabled: boolean;
  /** 没设密码的账号不能登录网页（比如从旧配置文件导入的使用者） */
  has_password: boolean;
  created_at: string;
}

export interface UserRow extends User {
  token_count: number;
}

export interface Token {
  id: number;
  user_id: number;
  username: string;
  name: string;
  key_hint: string;
  /** 在账号允许的范围里再收窄，["*"] 表示不收窄 */
  models: string[];
  enabled: boolean;
  created_at: string;
  last_used_at: string | null;
}

export interface CreatedToken {
  token: Token;
  /** 令牌明文，只在创建时返回这一次 */
  key: string;
}

export interface Price {
  input_per_mtok: number;
  output_per_mtok: number;
}

export interface Totals {
  requests: number;
  failed: number;
  prompt_tokens: number;
  completion_tokens: number;
  cost: number;
}

export interface Group extends Totals {
  key: string;
  label: string;
}

export interface Day extends Totals {
  /** 本地日期，YYYY-MM-DD */
  day: string;
}

export interface Summary {
  currency: string;
  totals: Totals;
  by_day: Day[];
  by_model: Group[];
  by_token: Group[];
  by_user?: Group[];
  by_channel?: Group[];
}

export type Outcome = "ok" | "upstream_error" | "client_disconnected";

export interface LogEntry {
  id: number;
  ts: string;
  request_id: string;
  user_id: number | null;
  owner: string;
  token: string;
  model: string;
  /** 个人页不返回 */
  channel: string | null;
  stream: boolean;
  outcome: Outcome;
  http_status: number;
  prompt_tokens: number;
  completion_tokens: number;
  /** 上游没报用量，token 数是估算的 */
  estimated: boolean;
  cost: number;
  attempts: number;
  latency_ms: number;
  ttft_ms: number | null;
  error: string | null;
}

export interface Logs {
  currency: string;
  entries: LogEntry[];
}

export interface MyModels {
  currency: string;
  models: { model: string; price: Price | null }[];
}

export interface ChannelView {
  id: number;
  name: string;
  base_url: string;
  /** 只有开头和末尾几位 */
  keys: string[];
  keys_error: string | null;
  priority: number;
  weight: number;
  /** 对外模型名 → 这个渠道里的真实模型名 */
  models: Record<string, string>;
  response_timeout_secs: number;
  idle_timeout_secs: number;
  enabled: boolean;
  created_at: string;
  updated_at: string;
}

export interface ChannelInput {
  name: string;
  base_url: string;
  priority: number;
  weight: number;
  models: Record<string, string>;
  response_timeout_secs: number;
  idle_timeout_secs: number;
  enabled: boolean;
  /** 修改时保留原来的哪几个 key（按原来的位置） */
  keep_keys: number[];
  add_keys: string[];
}

export interface ChannelTest {
  ok: boolean;
  latency_ms: number;
  status: number | null;
  models: string[];
  error: string | null;
}

export interface ModelRow {
  model: string;
  channels: { name: string; enabled: boolean; upstream: string }[];
  price: Price | null;
}

export interface ModelCatalog {
  currency: string;
  models: ModelRow[];
}

export class ApiError extends Error {
  readonly status: number;

  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

let onUnauthorized: (() => void) | null = null;

/** 登录过期时（接口返回 401）通知外层回到登录页。 */
export function setUnauthorizedHandler(handler: (() => void) | null) {
  onUnauthorized = handler;
}

async function request<T>(method: string, path: string, body?: unknown): Promise<T> {
  let response: Response;
  try {
    response = await fetch(path, {
      method,
      headers: body === undefined ? undefined : { "content-type": "application/json" },
      body: body === undefined ? undefined : JSON.stringify(body),
      credentials: "same-origin",
    });
  } catch {
    throw new ApiError(0, "连不上网关，请检查网络后重试");
  }
  if (response.status === 204) return undefined as T;
  const text = await response.text();
  let data: unknown = null;
  try {
    data = text ? JSON.parse(text) : null;
  } catch {
    // 不是 JSON，下面按状态码报错
  }
  if (!response.ok) {
    if (response.status === 401 && path !== "/api/login" && path !== "/api/me/password") onUnauthorized?.();
    const message =
      data && typeof data === "object" && "error" in data && typeof data.error === "string"
        ? data.error
        : `请求失败（HTTP ${response.status}）`;
    throw new ApiError(response.status, message);
  }
  return data as T;
}

export const api = {
  get: <T>(path: string) => request<T>("GET", path),
  post: <T>(path: string, body: unknown = {}) => request<T>("POST", path, body),
  put: <T>(path: string, body: unknown) => request<T>("PUT", path, body),
  patch: <T>(path: string, body: unknown) => request<T>("PATCH", path, body),
  delete: (path: string) => request<void>("DELETE", path),
};

export function errorMessage(error: unknown): string {
  if (error instanceof Error) return error.message;
  return String(error);
}

/** 模型名里有斜杠（deepseek/deepseek-flash），放进路径时逐段编码。 */
export function modelPath(model: string): string {
  return model.split("/").map(encodeURIComponent).join("/");
}

export function allModels(models: string[]): boolean {
  return models.includes("*");
}

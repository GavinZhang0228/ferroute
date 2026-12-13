// 各页面共用的小组件。

import {
  createContext,
  type ReactNode,
  useCallback,
  useContext,
  useEffect,
  useId,
  useRef,
  useState,
} from "react";
import { errorMessage } from "./api";

// ---------- 读取数据 ----------

export interface Loaded<T> {
  data: T | undefined;
  error: string | undefined;
  loading: boolean;
  reload: () => void;
}

/** 读取接口数据。重新读取时保留旧数据（页面不闪），读完再替换。 */
export function useLoad<T>(load: () => Promise<T>, deps: unknown[]): Loaded<T> {
  const [data, setData] = useState<T>();
  const [error, setError] = useState<string>();
  const [loading, setLoading] = useState(true);
  const [version, setVersion] = useState(0);
  const loadRef = useRef(load);
  loadRef.current = load;

  useEffect(() => {
    let alive = true;
    setLoading(true);
    setError(undefined);
    loadRef.current().then(
      (value) => {
        if (!alive) return;
        setData(value);
        setLoading(false);
      },
      (reason: unknown) => {
        if (!alive) return;
        setError(errorMessage(reason));
        setLoading(false);
      },
    );
    return () => {
      alive = false;
    };
  }, [...deps, version]);

  const reload = useCallback(() => setVersion((v) => v + 1), []);
  return { data, error, loading, reload };
}

/** 提交表单：记住"正在提交"和错误。 */
export function useAction() {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const run = useCallback(async <T,>(action: () => Promise<T>): Promise<T | undefined> => {
    setBusy(true);
    setError(undefined);
    try {
      return await action();
    } catch (reason) {
      setError(errorMessage(reason));
      return undefined;
    } finally {
      setBusy(false);
    }
  }, []);
  return { busy, error, setError, run };
}

// ---------- 提示 ----------

interface Toast {
  id: number;
  text: string;
}

const ToastContext = createContext<(text: string) => void>(() => {});

export function ToastProvider({ children }: { children: ReactNode }) {
  const [toasts, setToasts] = useState<Toast[]>([]);
  const nextId = useRef(1);
  const show = useCallback((text: string) => {
    const id = nextId.current++;
    setToasts((list) => [...list, { id, text }]);
    window.setTimeout(() => setToasts((list) => list.filter((t) => t.id !== id)), 3200);
  }, []);
  return (
    <ToastContext.Provider value={show}>
      {children}
      <div className="toasts" role="status" aria-live="polite">
        {toasts.map((toast) => (
          <div key={toast.id} className="toast">
            <CheckIcon />
            {toast.text}
          </div>
        ))}
      </div>
    </ToastContext.Provider>
  );
}

export function useToast() {
  return useContext(ToastContext);
}

// ---------- 图标（线条，跟随文字颜色） ----------

function Icon({ children, size = 16 }: { children: ReactNode; size?: number }) {
  return (
    <svg
      className="icon"
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.6"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {children}
    </svg>
  );
}

export const CheckIcon = () => (
  <Icon>
    <path d="M3.5 8.5l3 3 6-7" />
  </Icon>
);
export const CrossIcon = () => (
  <Icon>
    <path d="M4.5 4.5l7 7M11.5 4.5l-7 7" />
  </Icon>
);
export const AlertIcon = () => (
  <Icon>
    <path d="M8 2.5l6 11H2z" />
    <path d="M8 6.8v3M8 11.9v.1" />
  </Icon>
);
export const PauseIcon = () => (
  <Icon>
    <circle cx="8" cy="8" r="5.5" />
    <path d="M6.6 6v4M9.4 6v4" />
  </Icon>
);
export const CopyIcon = () => (
  <Icon>
    <rect x="5.5" y="5.5" width="8" height="8" rx="1.5" />
    <path d="M10.5 5.5v-2a1 1 0 00-1-1h-6a1 1 0 00-1 1v6a1 1 0 001 1h2" />
  </Icon>
);
export const PlusIcon = () => (
  <Icon>
    <path d="M8 3v10M3 8h10" />
  </Icon>
);
export const MenuIcon = () => (
  <Icon size={20}>
    <path d="M2.5 4.5h11M2.5 8h11M2.5 11.5h11" />
  </Icon>
);

/** Ferroute 的标志：几条线路汇到一处，再接出去。 */
export function RouteMark({ size = 22 }: { size?: number }) {
  return (
    <svg className="route-mark" width={size} height={size} viewBox="0 0 24 24" aria-hidden="true">
      <g fill="none" stroke="var(--steel)" strokeWidth="2" strokeLinecap="round">
        <path d="M2.5 5c6 0 6.5 7 12 7" />
        <path d="M2.5 12h12" />
        <path d="M2.5 19c6 0 6.5-7 12-7" />
        <path d="M14.5 12h7" />
      </g>
      <circle cx="14.5" cy="12" r="2.6" fill="var(--brass)" stroke="var(--surface)" strokeWidth="1.5" />
    </svg>
  );
}

// ---------- 状态 ----------

type Tone = "ok" | "bad" | "warn" | "off";

const toneIcon: Record<Tone, () => ReactNode> = {
  ok: CheckIcon,
  bad: CrossIcon,
  warn: AlertIcon,
  off: PauseIcon,
};

/** 状态一定是图标加文字，不只靠颜色。 */
export function Status({ tone, children }: { tone: Tone; children: ReactNode }) {
  const IconFor = toneIcon[tone];
  return (
    <span className={`status status-${tone}`}>
      <IconFor />
      {children}
    </span>
  );
}

export function EnabledStatus({ enabled }: { enabled: boolean }) {
  return enabled ? <Status tone="ok">启用</Status> : <Status tone="off">已停用</Status>;
}

// ---------- 页面结构 ----------

export function PageHeader({ title, children, actions }: { title: string; children?: ReactNode; actions?: ReactNode }) {
  return (
    <header className="page-header">
      <div className="page-heading">
        <h1>{title}</h1>
        {children && <p className="page-lede">{children}</p>}
      </div>
      {actions && <div className="page-actions">{actions}</div>}
    </header>
  );
}

export function ErrorBanner({ children, onRetry }: { children: ReactNode; onRetry?: () => void }) {
  return (
    <div className="banner banner-bad" role="alert">
      <AlertIcon />
      <span>{children}</span>
      {onRetry && (
        <button type="button" className="link-button" onClick={onRetry}>
          重新读取
        </button>
      )}
    </div>
  );
}

export function Empty({ title, children }: { title: string; children?: ReactNode }) {
  return (
    <div className="empty">
      <p className="empty-title">{title}</p>
      {children && <p className="empty-body">{children}</p>}
    </div>
  );
}

export function Loading() {
  return <p className="loading">正在读取……</p>;
}

// ---------- 选择 ----------

export interface Choice<T extends string> {
  value: T;
  label: string;
}

/** 一组互斥的按钮：时间范围、图表指标、分组方式。 */
export function Segmented<T extends string>({
  label,
  value,
  choices,
  onChange,
}: {
  label: string;
  value: T;
  choices: Choice<T>[];
  onChange: (value: T) => void;
}) {
  return (
    <div className="segmented" role="radiogroup" aria-label={label}>
      {choices.map((choice) => (
        <button
          key={choice.value}
          type="button"
          role="radio"
          aria-checked={choice.value === value}
          className={choice.value === value ? "is-active" : undefined}
          onClick={() => onChange(choice.value)}
        >
          {choice.label}
        </button>
      ))}
    </div>
  );
}

// ---------- 表单 ----------

export function Field({
  label,
  hint,
  children,
  wide,
}: {
  label: string;
  hint?: ReactNode;
  children: (id: string) => ReactNode;
  wide?: boolean;
}) {
  const id = useId();
  return (
    <div className={wide ? "field field-wide" : "field"}>
      <label htmlFor={id}>{label}</label>
      {children(id)}
      {hint && <p className="field-hint">{hint}</p>}
    </div>
  );
}

export function FormError({ error }: { error: string | undefined }) {
  if (!error) return null;
  return (
    <p className="form-error" role="alert">
      <AlertIcon />
      {error}
    </p>
  );
}

/** "全部模型" 或者 "只允许这些"。全部用 ["*"] 表示。 */
export function ModelPicker({
  value,
  onChange,
  options,
  allLabel = "全部模型",
}: {
  value: string[];
  onChange: (models: string[]) => void;
  options: string[];
  allLabel?: string;
}) {
  const all = value.includes("*");
  const name = useId();
  const [kept, setKept] = useState<string[]>(all ? [] : value);
  const chosen = all ? kept : value;
  const extra = chosen.filter((m) => !options.includes(m));
  const toggle = (model: string, checked: boolean) => {
    const next = checked ? [...chosen, model] : chosen.filter((m) => m !== model);
    setKept(next);
    onChange(next);
  };
  return (
    <fieldset className="model-picker">
      <legend className="visually-hidden">可用模型</legend>
      <label className="choice">
        <input type="radio" name={name} checked={all} onChange={() => onChange(["*"])} />
        {allLabel}
      </label>
      <label className="choice">
        <input type="radio" name={name} checked={!all} onChange={() => onChange(kept)} />
        只允许这些
      </label>
      {!all && (
        <div className="model-options">
          {options.length === 0 && extra.length === 0 && <p className="field-hint">还没有可选的模型。</p>}
          {[...options, ...extra].map((model) => (
            <label key={model} className="choice choice-model">
              <input type="checkbox" checked={chosen.includes(model)} onChange={(e) => toggle(model, e.target.checked)} />
              <code>{model}</code>
            </label>
          ))}
        </div>
      )}
    </fieldset>
  );
}

export function ModelList({ models, all = "全部" }: { models: string[]; all?: string }) {
  if (models.includes("*")) return <span className="muted">{all}</span>;
  if (models.length <= 2) return <span className="model-list">{models.join("、")}</span>;
  return (
    <span className="model-list" title={models.join("\n")}>
      {models.slice(0, 2).join("、")} 等 {models.length} 个
    </span>
  );
}

// ---------- 对话框 ----------

/** 用浏览器自带的 <dialog>：会挡住后面的页面，Esc 能关，焦点不会跑出去。 */
export function Dialog({
  open,
  title,
  onClose,
  children,
  wide,
}: {
  open: boolean;
  title: string;
  onClose: () => void;
  children: ReactNode;
  wide?: boolean;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const titleId = useId();
  useEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    if (open && !dialog.open) {
      dialog.showModal();
      // 浏览器默认把焦点放在第一个按钮（右上角的关闭）上，改成放在第一个输入框里
      dialog
        .querySelector<HTMLElement>(".dialog-body :is(input:not([type=hidden]):not([type=radio]):not([type=checkbox]), select, textarea):not(:disabled)")
        ?.focus();
    }
    if (!open && dialog.open) dialog.close();
  }, [open]);
  return (
    <dialog
      ref={ref}
      className={wide ? "dialog dialog-wide" : "dialog"}
      aria-labelledby={titleId}
      onClose={onClose}
      onCancel={(event) => {
        event.preventDefault();
        onClose();
      }}
    >
      {open && (
        <>
          <header className="dialog-header">
            <h2 id={titleId}>{title}</h2>
            <button type="button" className="icon-button" aria-label="关闭" onClick={onClose}>
              <CrossIcon />
            </button>
          </header>
          {children}
        </>
      )}
    </dialog>
  );
}

export function ConfirmDialog({
  open,
  title,
  children,
  confirm,
  danger,
  onConfirm,
  onClose,
}: {
  open: boolean;
  title: string;
  children: ReactNode;
  confirm: string;
  danger?: boolean;
  onConfirm: () => Promise<unknown>;
  onClose: () => void;
}) {
  const { busy, error, run, setError } = useAction();
  const close = () => {
    setError(undefined);
    onClose();
  };
  return (
    <Dialog open={open} title={title} onClose={close}>
      <div className="dialog-body">{children}</div>
      <FormError error={error} />
      <footer className="dialog-footer">
        <button type="button" className="button" onClick={close}>
          取消
        </button>
        <button
          type="button"
          className={danger ? "button button-danger" : "button button-primary"}
          disabled={busy}
          onClick={async () => {
            const ok = await run(async () => {
              await onConfirm();
              return true;
            });
            if (ok) onClose();
          }}
        >
          {busy ? "请稍候……" : confirm}
        </button>
      </footer>
    </Dialog>
  );
}

// ---------- 复制 ----------

async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    // 不是 HTTPS 时浏览器不给用剪贴板接口，退回老办法
    const area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "");
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.append(area);
    area.select();
    const ok = document.execCommand("copy");
    area.remove();
    return ok;
  }
}

export function CopyButton({ text, label = "复制", className }: { text: string; label?: string; className?: string }) {
  const [copied, setCopied] = useState(false);
  const timer = useRef<number>(undefined);
  useEffect(() => () => window.clearTimeout(timer.current), []);
  return (
    <button
      type="button"
      className={className ?? "button button-small"}
      onClick={async () => {
        if (await copyText(text)) {
          setCopied(true);
          window.clearTimeout(timer.current);
          timer.current = window.setTimeout(() => setCopied(false), 1800);
        }
      }}
    >
      {copied ? <CheckIcon /> : <CopyIcon />}
      {copied ? "已复制" : label}
    </button>
  );
}

/** 只显示一次的令牌或密码。 */
export function OneTimeSecret({ label, value, children }: { label: string; value: string; children?: ReactNode }) {
  return (
    <div className="secret">
      <p className="secret-label">{label}</p>
      <div className="secret-value">
        <code>{value}</code>
        <CopyButton text={value} className="button button-primary button-small" />
      </div>
      <p className="secret-note">
        <AlertIcon />
        只显示这一次，关掉后就看不到了。请现在复制，存到安全的地方。
      </p>
      {children}
    </div>
  );
}

export function CodeBlock({ code, label }: { code: string; label: string }) {
  return (
    <div className="code-block">
      <div className="code-block-bar">
        <span>{label}</span>
        <CopyButton text={code} />
      </div>
      <pre>
        <code>{code}</code>
      </pre>
    </div>
  );
}

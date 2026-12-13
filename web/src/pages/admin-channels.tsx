// 管理：渠道。渠道是网关背后的厂商账号：地址、key、提供哪些模型。

import { useState } from "react";
import { type ChannelInput, type ChannelTest, type ChannelView, api, errorMessage } from "../api";
import { duration } from "../format";
import {
  AlertIcon,
  CheckIcon,
  ConfirmDialog,
  CrossIcon,
  Dialog,
  Empty,
  EnabledStatus,
  ErrorBanner,
  Field,
  FormError,
  Loading,
  PageHeader,
  PlusIcon,
  Status,
  useAction,
  useLoad,
  useToast,
} from "../ui";

export function ChannelsPage() {
  const channels = useLoad(() => api.get<ChannelView[]>("/api/admin/channels"), []);
  const toast = useToast();
  const [editing, setEditing] = useState<ChannelView | "new" | null>(null);
  const [deleting, setDeleting] = useState<ChannelView | null>(null);

  const list = channels.data ?? [];
  return (
    <>
      <PageHeader
        title="渠道"
        actions={
          <button type="button" className="button button-primary" onClick={() => setEditing("new")}>
            <PlusIcon />
            新建渠道
          </button>
        }
      >
        渠道是网关背后的厂商账号。同一个模型配在几个渠道上时，先用优先级高的，出错了自动换下一个。key
        加密保存，这里只显示开头和末尾几位。
      </PageHeader>

      {channels.error && <ErrorBanner onRetry={channels.reload}>{channels.error}</ErrorBanner>}
      {!channels.data && channels.loading && <Loading />}
      {channels.data && list.length === 0 && (
        <Empty title="还没有渠道">点「新建渠道」，填上厂商的接口地址和 key，再写上这个渠道提供哪些模型。</Empty>
      )}
      <div className="channel-list">
        {list.map((channel) => (
          <ChannelCard
            key={channel.id}
            channel={channel}
            onEdit={() => setEditing(channel)}
            onDelete={() => setDeleting(channel)}
          />
        ))}
      </div>

      <Dialog
        open={editing !== null}
        title={editing === "new" ? "新建渠道" : `修改渠道 ${editing?.name ?? ""}`}
        wide
        onClose={() => setEditing(null)}
      >
        {editing !== null && (
          <ChannelForm
            key={editing === "new" ? "new" : editing.id}
            channel={editing === "new" ? null : editing}
            onCancel={() => setEditing(null)}
            onSaved={(saved) => {
              setEditing(null);
              channels.reload();
              toast(`已保存渠道 ${saved.name}，马上生效`);
            }}
          />
        )}
      </Dialog>

      <ConfirmDialog
        open={deleting !== null}
        title="删除渠道"
        confirm="删除"
        danger
        onClose={() => setDeleting(null)}
        onConfirm={async () => {
          if (!deleting) return;
          await api.delete(`/api/admin/channels/${deleting.id}`);
          toast(`已删除渠道 ${deleting.name}`);
          channels.reload();
        }}
      >
        <p>
          删除渠道 {deleting?.name} 后，它的 key 也一起删掉。只有这个渠道提供的模型会马上不能用。只是暂时不想用的话，可以在修改里停用。
        </p>
      </ConfirmDialog>
    </>
  );
}

function ChannelCard({ channel, onEdit, onDelete }: { channel: ChannelView; onEdit: () => void; onDelete: () => void }) {
  const [test, setTest] = useState<ChannelTest | null>(null);
  const [testError, setTestError] = useState<string>();
  const [testing, setTesting] = useState(false);
  const models = Object.entries(channel.models);

  const runTest = async () => {
    setTesting(true);
    setTest(null);
    setTestError(undefined);
    try {
      setTest(await api.post<ChannelTest>(`/api/admin/channels/${channel.id}/test`));
    } catch (error) {
      setTestError(errorMessage(error));
    } finally {
      setTesting(false);
    }
  };

  return (
    <article className={channel.enabled ? "sheet channel" : "sheet channel is-off"}>
      <header className="channel-header">
        <div>
          <h2 className="channel-name">{channel.name}</h2>
          <p className="channel-url">
            <code>{channel.base_url}</code>
          </p>
        </div>
        <div className="channel-actions">
          <EnabledStatus enabled={channel.enabled} />
          <button type="button" className="button button-small" disabled={testing || !channel.keys.length} onClick={runTest}>
            {testing ? "正在测试……" : "测试连接"}
          </button>
          <button type="button" className="button button-small" onClick={onEdit}>
            修改
          </button>
          <button type="button" className="button button-small button-quiet-danger" onClick={onDelete}>
            删除
          </button>
        </div>
      </header>

      {(test || testError) && <TestResult test={test} error={testError} models={models.map(([, upstream]) => upstream)} />}

      <dl className="channel-facts">
        <div>
          <dt>优先级</dt>
          <dd>{channel.priority}</dd>
        </div>
        <div>
          <dt>权重</dt>
          <dd>{channel.weight}</dd>
        </div>
        <div>
          <dt>首个响应超时</dt>
          <dd>{channel.response_timeout_secs} 秒</dd>
        </div>
        <div>
          <dt>流式间隔超时</dt>
          <dd>{channel.idle_timeout_secs} 秒</dd>
        </div>
        <div className="channel-keys">
          <dt>key</dt>
          <dd>
            {channel.keys_error ? (
              <Status tone="bad">{channel.keys_error}</Status>
            ) : channel.keys.length ? (
              channel.keys.map((key, i) => (
                <code key={i} className="key-hint">
                  {key}
                </code>
              ))
            ) : (
              <Status tone="warn">还没有 key</Status>
            )}
          </dd>
        </div>
      </dl>

      {models.length > 0 ? (
        <table className="table table-compact model-map">
          <thead>
            <tr>
              <th>对外的模型名</th>
              <th>厂商那边的模型名</th>
            </tr>
          </thead>
          <tbody>
            {models.map(([name, upstream]) => (
              <tr key={name}>
                <td>
                  <code className="model-name">{name}</code>
                </td>
                <td>
                  <code className="model-name muted-code">{upstream}</code>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : (
        <p className="footnote">还没有配置模型，这个渠道不会被用到。</p>
      )}
    </article>
  );
}

function TestResult({ test, error, models }: { test: ChannelTest | null; error?: string; models: string[] }) {
  if (error) {
    return (
      <div className="banner banner-bad" role="status">
        <AlertIcon />
        <span>{error}</span>
      </div>
    );
  }
  if (!test) return null;
  if (!test.ok) {
    return (
      <div className="banner banner-bad" role="status">
        <CrossIcon />
        <span>
          连接失败（用时 {duration(test.latency_ms)}）：{test.error}
        </span>
      </div>
    );
  }
  const missing = test.models.length ? models.filter((m) => !test.models.includes(m)) : [];
  return (
    <div className={missing.length ? "banner banner-warn" : "banner banner-ok"} role="status">
      {missing.length ? <AlertIcon /> : <CheckIcon />}
      <span>
        连接正常，用时 {duration(test.latency_ms)}。
        {test.models.length > 0 && `厂商列出了 ${test.models.length} 个模型。`}
        {missing.length > 0 && `下面这些不在厂商的列表里，请核对名字：${missing.join("、")}`}
      </span>
    </div>
  );
}

interface ModelRowState {
  id: number;
  name: string;
  upstream: string;
}

let rowId = 1;

function ChannelForm({
  channel,
  onCancel,
  onSaved,
}: {
  channel: ChannelView | null;
  onCancel: () => void;
  onSaved: (channel: ChannelView) => void;
}) {
  const [name, setName] = useState(channel?.name ?? "");
  const [baseUrl, setBaseUrl] = useState(channel?.base_url ?? "");
  const [priority, setPriority] = useState(String(channel?.priority ?? 0));
  const [weight, setWeight] = useState(String(channel?.weight ?? 1));
  const [responseTimeout, setResponseTimeout] = useState(String(channel?.response_timeout_secs ?? 600));
  const [idleTimeout, setIdleTimeout] = useState(String(channel?.idle_timeout_secs ?? 300));
  const [enabled, setEnabled] = useState(channel?.enabled ?? true);
  const [keep, setKeep] = useState<boolean[]>(channel?.keys.map(() => true) ?? []);
  const [newKeys, setNewKeys] = useState("");
  const [rows, setRows] = useState<ModelRowState[]>(() => {
    const entries = Object.entries(channel?.models ?? {});
    const list = entries.map(([n, upstream]) => ({ id: rowId++, name: n, upstream }));
    return list.length ? list : [{ id: rowId++, name: "", upstream: "" }];
  });
  const { busy, error, setError, run } = useAction();

  const setRow = (id: number, patch: Partial<ModelRowState>) =>
    setRows((list) => list.map((row) => (row.id === id ? { ...row, ...patch } : row)));

  const submit = async () => {
    const models: Record<string, string> = {};
    for (const row of rows) {
      const outer = row.name.trim();
      const upstream = row.upstream.trim();
      if (!outer && !upstream) continue;
      if (!outer) {
        setError("有一行没填对外的模型名");
        return;
      }
      if (outer in models) {
        setError(`对外的模型名 ${outer} 写了两次`);
        return;
      }
      // 厂商那边的名字没填，就和对外的名字一样
      models[outer] = upstream || outer;
    }
    const input: ChannelInput = {
      name,
      base_url: baseUrl,
      priority: Number(priority),
      weight: Number(weight),
      models,
      response_timeout_secs: Number(responseTimeout),
      idle_timeout_secs: Number(idleTimeout),
      enabled,
      keep_keys: channel ? keep.flatMap((k, i) => (k ? [i] : [])) : [],
      add_keys: newKeys
        .split(/\s+/)
        .map((k) => k.trim())
        .filter(Boolean),
    };
    const saved = await run(() =>
      channel ? api.put<ChannelView>(`/api/admin/channels/${channel.id}`, input) : api.post<ChannelView>("/api/admin/channels", input),
    );
    if (saved) onSaved(saved);
  };

  return (
    <form
      className="dialog-body form"
      onSubmit={(event) => {
        event.preventDefault();
        void submit();
      }}
    >
      <div className="form-row">
        <Field label="名称" hint="只是给人看的，比如 deepseek-official。">
          {(id) => <input id={id} required maxLength={64} value={name} onChange={(e) => setName(e.target.value)} autoFocus={!channel} />}
        </Field>
        <Field label="接口地址" hint="厂商兼容 OpenAI 的地址，一般以 /v1 结尾。网关会在后面接上 /chat/completions。">
          {(id) => (
            <input
              id={id}
              required
              type="url"
              placeholder="https://api.deepseek.com/v1"
              value={baseUrl}
              onChange={(e) => setBaseUrl(e.target.value)}
            />
          )}
        </Field>
      </div>

      <fieldset className="fieldset">
        <legend>模型</legend>
        <p className="field-hint">
          左边是同事调用时写的名字，右边是厂商那边的真实名字。两边一样的话右边可以不填。
        </p>
        <div className="model-rows">
          {rows.map((row, index) => (
            <div key={row.id} className="model-row">
              <input
                aria-label={`第 ${index + 1} 行：对外的模型名`}
                placeholder="deepseek/deepseek-flash"
                value={row.name}
                onChange={(e) => setRow(row.id, { name: e.target.value })}
              />
              <span className="model-row-arrow" aria-hidden="true">
                ⟶
              </span>
              <input
                aria-label={`第 ${index + 1} 行：厂商那边的模型名`}
                placeholder="deepseek-chat"
                value={row.upstream}
                onChange={(e) => setRow(row.id, { upstream: e.target.value })}
              />
              <button
                type="button"
                className="icon-button"
                aria-label={`删除第 ${index + 1} 行`}
                onClick={() => setRows((list) => (list.length > 1 ? list.filter((r) => r.id !== row.id) : [{ ...row, name: "", upstream: "" }]))}
              >
                <CrossIcon />
              </button>
            </div>
          ))}
        </div>
        <button type="button" className="link-button" onClick={() => setRows((list) => [...list, { id: rowId++, name: "", upstream: "" }])}>
          再加一个模型
        </button>
      </fieldset>

      <fieldset className="fieldset">
        <legend>key</legend>
        {channel && channel.keys.length > 0 && (
          <div className="key-keep">
            {channel.keys.map((key, i) => (
              <label key={i} className="choice">
                <input
                  type="checkbox"
                  checked={keep[i] ?? true}
                  onChange={(e) => setKeep((list) => list.map((k, j) => (j === i ? e.target.checked : k)))}
                />
                保留 <code className="key-hint">{key}</code>
              </label>
            ))}
          </div>
        )}
        {channel?.keys_error && <p className="form-error">{channel.keys_error}。请重新填写 key。</p>}
        <Field
          label={channel?.keys.length ? "再加 key" : "填写 key"}
          hint="一行一个。填了几个的话，每次请求轮流用其中一个，分摊厂商的限流。保存后只显示开头和末尾几位。"
          wide
        >
          {(id) => (
            <textarea
              id={id}
              rows={3}
              spellCheck={false}
              autoComplete="off"
              placeholder="sk-..."
              value={newKeys}
              onChange={(e) => setNewKeys(e.target.value)}
            />
          )}
        </Field>
      </fieldset>

      <div className="form-row form-row-4">
        <Field label="优先级" hint="数字大的先用。">
          {(id) => <input id={id} type="number" step={1} required value={priority} onChange={(e) => setPriority(e.target.value)} />}
        </Field>
        <Field label="权重" hint="同一优先级里按权重分流量。">
          {(id) => <input id={id} type="number" min={1} step={1} required value={weight} onChange={(e) => setWeight(e.target.value)} />}
        </Field>
        <Field label="首个响应超时（秒）" hint="等厂商开始回复的最长时间。">
          {(id) => (
            <input
              id={id}
              type="number"
              min={1}
              max={3600}
              required
              value={responseTimeout}
              onChange={(e) => setResponseTimeout(e.target.value)}
            />
          )}
        </Field>
        <Field label="流式间隔超时（秒）" hint="流式输出时两段之间最长隔多久。">
          {(id) => (
            <input id={id} type="number" min={1} max={3600} required value={idleTimeout} onChange={(e) => setIdleTimeout(e.target.value)} />
          )}
        </Field>
      </div>

      <label className="choice">
        <input type="checkbox" checked={enabled} onChange={(e) => setEnabled(e.target.checked)} />
        启用这个渠道
      </label>

      <FormError error={error} />
      <footer className="dialog-footer">
        <button type="button" className="button" onClick={onCancel}>
          取消
        </button>
        <button type="submit" className="button button-primary" disabled={busy}>
          {busy ? "正在保存……" : "保存"}
        </button>
      </footer>
    </form>
  );
}

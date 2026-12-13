// 令牌：个人页管理自己的，管理页能看到并管理所有人的。

import { useState } from "react";
import {
  type CreatedToken,
  type ModelCatalog,
  type MyModels,
  type Token,
  type UserRow,
  allModels,
  api,
} from "../api";
import { ago, date } from "../format";
import { navigate } from "../router";
import {
  CodeBlock,
  ConfirmDialog,
  Dialog,
  Empty,
  EnabledStatus,
  ErrorBanner,
  Field,
  FormError,
  Loading,
  ModelList,
  ModelPicker,
  OneTimeSecret,
  PageHeader,
  PlusIcon,
  useAction,
  useLoad,
  useToast,
} from "../ui";

export function TokensPage({ admin }: { admin: boolean }) {
  const base = admin ? "/api/admin/tokens" : "/api/me/tokens";
  const tokens = useLoad(() => api.get<Token[]>(base), [base]);
  // 能选的模型：个人页是自己能用的，管理页是所有配了渠道的
  const models = useLoad(
    () =>
      admin
        ? api.get<ModelCatalog>("/api/admin/models").then((c) => c.models.filter((m) => m.channels.length).map((m) => m.model))
        : api.get<MyModels>("/api/me/models").then((m) => m.models.map((x) => x.model)),
    [admin],
  );
  const users = useLoad(() => (admin ? api.get<UserRow[]>("/api/admin/users") : Promise.resolve([])), [admin]);
  const toast = useToast();

  const [editing, setEditing] = useState<Token | "new" | null>(null);
  const [created, setCreated] = useState<CreatedToken | null>(null);
  const [deleting, setDeleting] = useState<Token | null>(null);

  const toggle = async (token: Token) => {
    try {
      await api.patch<Token>(`${base}/${token.id}`, { enabled: !token.enabled });
      toast(token.enabled ? `已停用「${token.name}」` : `已启用「${token.name}」`);
      tokens.reload();
    } catch (error) {
      toast(error instanceof Error ? error.message : String(error));
    }
  };

  const list = tokens.data ?? [];
  return (
    <>
      <PageHeader
        title={admin ? "全部令牌" : "令牌"}
        actions={
          <button type="button" className="button button-primary" onClick={() => setEditing("new")}>
            <PlusIcon />
            新建令牌
          </button>
        }
      >
        {admin
          ? "所有人的令牌。停用或删除后马上生效，用它的程序会收到 401。"
          : "程序调用接口时用令牌证明身份。建议每个项目或每台机器用一个单独的令牌，出了问题可以单独停用。"}
      </PageHeader>

      {tokens.error && <ErrorBanner onRetry={tokens.reload}>{tokens.error}</ErrorBanner>}
      {!tokens.data && tokens.loading && <Loading />}
      {tokens.data && list.length === 0 && (
        <Empty title="还没有令牌">
          {admin ? "使用者可以在自己的令牌页新建，管理员也可以在这里代建。" : "点「新建令牌」，建好后复制保存，用在程序里。"}
        </Empty>
      )}
      {list.length > 0 && (
        <div className="sheet table-wrap">
          <table className="table">
            <thead>
              <tr>
                {admin && <th>使用者</th>}
                <th>名称</th>
                <th>令牌</th>
                <th>可用模型</th>
                <th>最近使用</th>
                <th className="hide-sm">创建于</th>
                <th>状态</th>
                <th className="actions-col">
                  <span className="visually-hidden">操作</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {list.map((token) => (
                <tr key={token.id} className={token.enabled ? undefined : "is-off"}>
                  {admin && <td>{token.username}</td>}
                  <td className="strong">{token.name}</td>
                  <td>
                    <code className="key-hint">{token.key_hint}</code>
                  </td>
                  <td>
                    <ModelList models={token.models} all="账号能用的全部" />
                  </td>
                  <td>{ago(token.last_used_at)}</td>
                  <td className="hide-sm">{date(token.created_at)}</td>
                  <td>
                    <EnabledStatus enabled={token.enabled} />
                  </td>
                  <td className="actions-col">
                    <div className="row-actions">
                      <button type="button" className="link-button" onClick={() => setEditing(token)}>
                        修改
                      </button>
                      <button type="button" className="link-button" onClick={() => toggle(token)}>
                        {token.enabled ? "停用" : "启用"}
                      </button>
                      <button type="button" className="link-button link-danger" onClick={() => setDeleting(token)}>
                        删除
                      </button>
                    </div>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}

      <TokenDialog
        admin={admin}
        base={base}
        token={editing}
        models={models.data ?? []}
        users={users.data ?? []}
        onClose={() => setEditing(null)}
        onSaved={(result) => {
          setEditing(null);
          tokens.reload();
          if ("key" in result) setCreated(result);
          else toast(`已保存「${result.name}」`);
        }}
      />

      <Dialog open={created !== null} title="令牌已创建" onClose={() => setCreated(null)}>
        {created && (
          <div className="dialog-body">
            <OneTimeSecret label={`「${created.token.name}」的令牌`} value={created.key}>
              <CodeBlock
                label="试一下：列出能用的模型"
                code={`curl ${location.origin}/v1/models \\\n  -H "Authorization: Bearer ${created.key}"`}
              />
            </OneTimeSecret>
            <footer className="dialog-footer">
              {!admin && (
                <button
                  type="button"
                  className="button"
                  onClick={() => {
                    setCreated(null);
                    navigate("/models");
                  }}
                >
                  看接入示例
                </button>
              )}
              <button type="button" className="button button-primary" onClick={() => setCreated(null)}>
                我已保存
              </button>
            </footer>
          </div>
        )}
      </Dialog>

      <ConfirmDialog
        open={deleting !== null}
        title="删除令牌"
        confirm="删除"
        danger
        onClose={() => setDeleting(null)}
        onConfirm={async () => {
          if (!deleting) return;
          await api.delete(`${base}/${deleting.id}`);
          toast(`已删除「${deleting.name}」`);
          tokens.reload();
        }}
      >
        <p>
          删除「{deleting?.name}」后，用它的程序会马上调用失败，删掉的令牌不能恢复。调用记录会保留。
        </p>
      </ConfirmDialog>
    </>
  );
}

function TokenDialog({
  admin,
  base,
  token,
  models,
  users,
  onClose,
  onSaved,
}: {
  admin: boolean;
  base: string;
  token: Token | "new" | null;
  models: string[];
  users: UserRow[];
  onClose: () => void;
  onSaved: (result: Token | CreatedToken) => void;
}) {
  const isNew = token === "new";
  return (
    <Dialog open={token !== null} title={isNew ? "新建令牌" : "修改令牌"} onClose={onClose}>
      {token !== null && (
        <TokenForm
          key={isNew ? "new" : token.id}
          admin={admin}
          base={base}
          token={isNew ? null : token}
          models={models}
          users={users}
          onCancel={onClose}
          onSaved={onSaved}
        />
      )}
    </Dialog>
  );
}

function TokenForm({
  admin,
  base,
  token,
  models,
  users,
  onCancel,
  onSaved,
}: {
  admin: boolean;
  base: string;
  token: Token | null;
  models: string[];
  users: UserRow[];
  onCancel: () => void;
  onSaved: (result: Token | CreatedToken) => void;
}) {
  const [name, setName] = useState(token?.name ?? "");
  const [scope, setScope] = useState<string[]>(token?.models ?? ["*"]);
  const [userId, setUserId] = useState("");
  const { busy, error, setError, run } = useAction();

  const submit = async () => {
    if (!scope.length) {
      setError("至少选一个模型，或者选「账号能用的全部模型」");
      return;
    }
    const result = await run(async () => {
      if (token) return api.patch<Token>(`${base}/${token.id}`, { name, models: scope });
      const body = admin ? { user_id: Number(userId), name, models: scope } : { name, models: scope };
      return api.post<CreatedToken>(base, body);
    });
    if (result) onSaved(result);
  };

  return (
    <form
      className="dialog-body form"
      onSubmit={(event) => {
        event.preventDefault();
        void submit();
      }}
    >
      {admin && !token && (
        <Field label="给谁用">
          {(id) => (
            <select id={id} required value={userId} onChange={(e) => setUserId(e.target.value)}>
              <option value="" disabled>
                选择使用者
              </option>
              {users.map((user) => (
                <option key={user.id} value={user.id}>
                  {user.display_name ? `${user.display_name}（${user.username}）` : user.username}
                </option>
              ))}
            </select>
          )}
        </Field>
      )}
      <Field label="名称" hint="写清楚用在哪里，比如「客服机器人」「张三的笔记本」。">
        {(id) => (
          <input id={id} required maxLength={64} value={name} onChange={(e) => setName(e.target.value)} autoFocus />
        )}
      </Field>
      <Field label="可用模型" hint="不能超出账号本身允许的范围。">
        {() => <ModelPicker value={scope} onChange={setScope} options={models} allLabel="账号能用的全部模型" />}
      </Field>
      {token && allModels(token.models) !== allModels(scope) && (
        <p className="field-hint">改动保存后马上生效。</p>
      )}
      <FormError error={error} />
      <footer className="dialog-footer">
        <button type="button" className="button" onClick={onCancel}>
          取消
        </button>
        <button type="submit" className="button button-primary" disabled={busy}>
          {busy ? "正在保存……" : token ? "保存" : "创建"}
        </button>
      </footer>
    </form>
  );
}

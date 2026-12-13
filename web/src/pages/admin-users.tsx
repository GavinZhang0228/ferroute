// 管理：用户。管理员建账号、改权限、重置密码。

import { useState } from "react";
import { type ModelCatalog, type Role, type User, type UserRow, api } from "../api";
import { date } from "../format";
import {
  ConfirmDialog,
  Dialog,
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
  Status,
  useAction,
  useLoad,
  useToast,
} from "../ui";

export function UsersPage({ me }: { me: User }) {
  const users = useLoad(() => api.get<UserRow[]>("/api/admin/users"), []);
  const models = useLoad(
    () => api.get<ModelCatalog>("/api/admin/models").then((c) => c.models.filter((m) => m.channels.length).map((m) => m.model)),
    [],
  );
  const toast = useToast();
  const [editing, setEditing] = useState<UserRow | "new" | null>(null);
  const [resetting, setResetting] = useState<UserRow | null>(null);
  const [deleting, setDeleting] = useState<UserRow | null>(null);
  const [password, setPassword] = useState<{ user: string; password: string } | null>(null);

  return (
    <>
      <PageHeader
        title="用户"
        actions={
          <button type="button" className="button button-primary" onClick={() => setEditing("new")}>
            <PlusIcon />
            新建用户
          </button>
        }
      >
        能登录这个网页、能建令牌的人。普通用户只能看自己的用量，管理员能管理所有东西。
      </PageHeader>

      {users.error && <ErrorBanner onRetry={users.reload}>{users.error}</ErrorBanner>}
      {!users.data && users.loading && <Loading />}
      {users.data && (
        <div className="sheet table-wrap">
          <table className="table">
            <thead>
              <tr>
                <th>用户</th>
                <th>团队</th>
                <th>角色</th>
                <th>可用模型</th>
                <th className="num">令牌</th>
                <th>状态</th>
                <th className="hide-sm">创建于</th>
                <th className="actions-col">
                  <span className="visually-hidden">操作</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {users.data.map((user) => (
                <tr key={user.id} className={user.enabled ? undefined : "is-off"}>
                  <td>
                    <span className="strong">{user.display_name || user.username}</span>
                    {(user.display_name || user.id === me.id) && (
                      <span className="cell-note">
                        {user.display_name ? user.username : ""}
                        {user.id === me.id ? "（你）" : ""}
                      </span>
                    )}
                  </td>
                  <td>{user.team ?? <span className="muted">—</span>}</td>
                  <td>{user.role === "admin" ? "管理员" : "普通用户"}</td>
                  <td>
                    <ModelList models={user.models} />
                  </td>
                  <td className="num">{user.token_count}</td>
                  <td>
                    {!user.enabled ? (
                      <EnabledStatus enabled={false} />
                    ) : user.has_password ? (
                      <EnabledStatus enabled />
                    ) : (
                      <Status tone="warn">没有密码</Status>
                    )}
                  </td>
                  <td className="hide-sm">{date(user.created_at)}</td>
                  <td className="actions-col">
                    <div className="row-actions">
                      <button type="button" className="link-button" onClick={() => setEditing(user)}>
                        修改
                      </button>
                      <button type="button" className="link-button" onClick={() => setResetting(user)}>
                        {user.has_password ? "重置密码" : "设密码"}
                      </button>
                      {user.id !== me.id && (
                        <button type="button" className="link-button link-danger" onClick={() => setDeleting(user)}>
                          删除
                        </button>
                      )}
                    </div>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      {users.data?.some((u) => !u.has_password) && (
        <p className="footnote">
          「没有密码」的账号是从旧配置文件导入的，令牌照常能用，但不能登录网页。点「设密码」后就能登录了。
        </p>
      )}

      <Dialog open={editing !== null} title={editing === "new" ? "新建用户" : "修改用户"} onClose={() => setEditing(null)}>
        {editing !== null && (
          <UserForm
            key={editing === "new" ? "new" : editing.id}
            user={editing === "new" ? null : editing}
            me={me}
            models={models.data ?? []}
            onCancel={() => setEditing(null)}
            onSaved={(user, generated) => {
              setEditing(null);
              users.reload();
              if (generated) setPassword({ user: user.username, password: generated });
              else toast(`已保存 ${user.username}`);
            }}
          />
        )}
      </Dialog>

      <Dialog open={resetting !== null} title={resetting?.has_password ? "重置密码" : "设密码"} onClose={() => setResetting(null)}>
        {resetting && (
          <PasswordForm
            user={resetting}
            onCancel={() => setResetting(null)}
            onDone={(generated) => {
              const name = resetting.username;
              setResetting(null);
              users.reload();
              if (generated) setPassword({ user: name, password: generated });
              else toast(`已修改 ${name} 的密码`);
            }}
          />
        )}
      </Dialog>

      <Dialog open={password !== null} title="新密码" onClose={() => setPassword(null)}>
        {password && (
          <div className="dialog-body">
            <OneTimeSecret label={`${password.user} 的登录密码`} value={password.password}>
              <p className="field-hint">把用户名和密码私下发给对方，提醒对方登录后点「改密码」换成自己的。</p>
            </OneTimeSecret>
            <footer className="dialog-footer">
              <button type="button" className="button button-primary" onClick={() => setPassword(null)}>
                我已保存
              </button>
            </footer>
          </div>
        )}
      </Dialog>

      <ConfirmDialog
        open={deleting !== null}
        title="删除用户"
        confirm="删除"
        danger
        onClose={() => setDeleting(null)}
        onConfirm={async () => {
          if (!deleting) return;
          await api.delete(`/api/admin/users/${deleting.id}`);
          toast(`已删除 ${deleting.username}`);
          users.reload();
        }}
      >
        <p>
          删除 {deleting?.display_name || deleting?.username} 后，这个账号的 {deleting?.token_count ?? 0}{" "}
          个令牌会一起删掉，用这些令牌的程序会马上调用失败。调用记录会保留。只是暂时不让用的话，可以在修改里停用。
        </p>
      </ConfirmDialog>
    </>
  );
}

function UserForm({
  user,
  me,
  models,
  onCancel,
  onSaved,
}: {
  user: UserRow | null;
  me: User;
  models: string[];
  onCancel: () => void;
  onSaved: (user: User, generatedPassword: string | null) => void;
}) {
  const [username, setUsername] = useState(user?.username ?? "");
  const [displayName, setDisplayName] = useState(user?.display_name ?? "");
  const [team, setTeam] = useState(user?.team ?? "");
  const [role, setRole] = useState<Role>(user?.role ?? "user");
  const [scope, setScope] = useState<string[]>(user?.models ?? ["*"]);
  const [enabled, setEnabled] = useState(user?.enabled ?? true);
  const [password, setPassword] = useState("");
  const { busy, error, setError, run } = useAction();
  const self = user?.id === me.id;

  const submit = async () => {
    if (!scope.length) {
      setError("至少选一个模型，或者选「全部模型」");
      return;
    }
    const result = await run(async () => {
      if (user) {
        const saved = await api.patch<User>(`/api/admin/users/${user.id}`, {
          username,
          display_name: displayName,
          team,
          role,
          models: scope,
          enabled,
        });
        return { saved, generated: null };
      }
      const created = await api.post<User & { password: string | null }>("/api/admin/users", {
        username,
        display_name: displayName,
        team: team || null,
        role,
        models: scope,
        password: password || null,
      });
      return { saved: created, generated: created.password };
    });
    if (result) onSaved(result.saved, result.generated);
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
        <Field label="用户名" hint="登录用，不区分大小写。">
          {(id) => (
            <input
              id={id}
              required
              maxLength={32}
              autoComplete="off"
              value={username}
              onChange={(e) => setUsername(e.target.value)}
              autoFocus={!user}
            />
          )}
        </Field>
        <Field label="显示名" hint="可以写中文名，用量报表里显示这个。">
          {(id) => <input id={id} maxLength={64} value={displayName} onChange={(e) => setDisplayName(e.target.value)} />}
        </Field>
      </div>
      <Field label="团队" hint="可以不填。">
        {(id) => <input id={id} maxLength={64} value={team} onChange={(e) => setTeam(e.target.value)} />}
      </Field>
      <Field label="角色">
        {() => (
          <div className="choices" role="radiogroup" aria-label="角色">
            <label className="choice">
              <input type="radio" checked={role === "user"} disabled={self} onChange={() => setRole("user")} />
              普通用户
            </label>
            <label className="choice">
              <input type="radio" checked={role === "admin"} onChange={() => setRole("admin")} />
              管理员
            </label>
          </div>
        )}
      </Field>
      <Field label="可用模型" hint="这个账号的令牌只能调用这些模型。选「全部模型」的话，以后新加的模型也自动能用。">
        {() => <ModelPicker value={scope} onChange={setScope} options={models} />}
      </Field>
      {user ? (
        <label className="choice">
          <input type="checkbox" checked={enabled} disabled={self} onChange={(e) => setEnabled(e.target.checked)} />
          启用这个账号（停用后不能登录，令牌也都不能用）
        </label>
      ) : (
        <Field label="初始密码" hint="留空会自动生成一个随机密码。至少 8 个字符。">
          {(id) => (
            <input
              id={id}
              type="text"
              minLength={8}
              maxLength={128}
              autoComplete="new-password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
            />
          )}
        </Field>
      )}
      <FormError error={error} />
      <footer className="dialog-footer">
        <button type="button" className="button" onClick={onCancel}>
          取消
        </button>
        <button type="submit" className="button button-primary" disabled={busy}>
          {busy ? "正在保存……" : user ? "保存" : "创建"}
        </button>
      </footer>
    </form>
  );
}

function PasswordForm({
  user,
  onCancel,
  onDone,
}: {
  user: UserRow;
  onCancel: () => void;
  onDone: (generated: string | null) => void;
}) {
  const [password, setPassword] = useState("");
  const { busy, error, run } = useAction();
  return (
    <form
      className="dialog-body form"
      onSubmit={async (event) => {
        event.preventDefault();
        const result = await run(() =>
          api.post<{ password: string | null }>(`/api/admin/users/${user.id}/password`, { password: password || null }),
        );
        if (result) onDone(result.password);
      }}
    >
      <p>
        给 {user.display_name || user.username} 设一个新密码。{user.has_password && "这个账号在别处的登录会全部退出。"}
      </p>
      <Field label="新密码" hint="留空会自动生成一个随机密码。至少 8 个字符。">
        {(id) => (
          <input
            id={id}
            type="text"
            minLength={8}
            maxLength={128}
            autoComplete="new-password"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            autoFocus
          />
        )}
      </Field>
      <FormError error={error} />
      <footer className="dialog-footer">
        <button type="button" className="button" onClick={onCancel}>
          取消
        </button>
        <button type="submit" className="button button-primary" disabled={busy}>
          {busy ? "正在保存……" : password ? "保存密码" : "生成密码"}
        </button>
      </footer>
    </form>
  );
}

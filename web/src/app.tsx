// 整体框架：登录状态、左侧导航、按路径显示页面。

import { type ReactNode, useEffect, useState } from "react";
import { type User, api, setUnauthorizedHandler } from "./api";
import { ChannelsPage } from "./pages/admin-channels";
import { ModelPricesPage } from "./pages/admin-models";
import { UsersPage } from "./pages/admin-users";
import { LoginPage } from "./pages/login";
import { LogsPage } from "./pages/logs";
import { ModelsPage } from "./pages/models";
import { OverviewPage } from "./pages/overview";
import { TokensPage } from "./pages/tokens";
import { Link, navigate, usePath } from "./router";
import { Dialog, Empty, Field, FormError, MenuIcon, RouteMark, ToastProvider, useAction, useToast } from "./ui";

interface NavItem {
  path: string;
  label: string;
}

const MINE: NavItem[] = [
  { path: "/", label: "概览" },
  { path: "/tokens", label: "令牌" },
  { path: "/models", label: "模型" },
  { path: "/logs", label: "调用记录" },
];

const ADMIN: NavItem[] = [
  { path: "/admin", label: "总览" },
  { path: "/admin/users", label: "用户" },
  { path: "/admin/tokens", label: "全部令牌" },
  { path: "/admin/channels", label: "渠道" },
  { path: "/admin/models", label: "模型价格" },
  { path: "/admin/logs", label: "调用日志" },
];

const TITLES = Object.fromEntries([...MINE, ...ADMIN].map((item) => [item.path, item.label]));

export function App() {
  const [user, setUser] = useState<User | null | undefined>(undefined);

  useEffect(() => {
    setUnauthorizedHandler(() => setUser(null));
    api.get<User>("/api/me").then(setUser, () => setUser(null));
    return () => setUnauthorizedHandler(null);
  }, []);

  return <ToastProvider>{user === undefined ? null : user ? <Shell user={user} onUser={setUser} /> : <LoginPage onLogin={setUser} />}</ToastProvider>;
}

function Shell({ user, onUser }: { user: User; onUser: (user: User | null) => void }) {
  const path = usePath();
  const [menuOpen, setMenuOpen] = useState(false);
  const [passwordOpen, setPasswordOpen] = useState(false);
  const isAdmin = user.role === "admin";

  useEffect(() => {
    const title = TITLES[path];
    document.title = title ? `${title} - Ferroute` : "Ferroute";
    setMenuOpen(false);
  }, [path]);

  const logout = async () => {
    try {
      await api.post("/api/logout");
    } finally {
      onUser(null);
      navigate("/", { replace: true });
    }
  };

  const nav = (items: NavItem[]) =>
    items.map((item) => (
      <li key={item.path}>
        <Link to={item.path} className="nav-link" aria-current={path === item.path ? "page" : undefined}>
          {item.label}
        </Link>
      </li>
    ));

  return (
    <div className="shell">
      <a className="skip-link" href="#main">
        跳到正文
      </a>
      <aside className={menuOpen ? "rail is-open" : "rail"}>
        <div className="rail-top">
          <Link to="/" className="wordmark">
            <RouteMark />
            Ferroute
          </Link>
          <button
            type="button"
            className="icon-button rail-menu"
            aria-expanded={menuOpen}
            aria-controls="rail-nav"
            aria-label="菜单"
            onClick={() => setMenuOpen((open) => !open)}
          >
            <MenuIcon />
          </button>
        </div>
        <div id="rail-nav" className="rail-body">
          <nav aria-label="页面">
            <p className="nav-group">我的</p>
            <ul className="nav-list">{nav(MINE)}</ul>
            {isAdmin && (
              <>
                <p className="nav-group">管理</p>
                <ul className="nav-list">{nav(ADMIN)}</ul>
              </>
            )}
          </nav>
          <div className="rail-user">
            <p className="rail-user-name">{user.display_name || user.username}</p>
            <p className="rail-user-meta">
              {user.username}
              {isAdmin ? "，管理员" : ""}
            </p>
            <div className="rail-user-actions">
              <button type="button" className="link-button" onClick={() => setPasswordOpen(true)}>
                改密码
              </button>
              <button type="button" className="link-button" onClick={logout}>
                退出登录
              </button>
            </div>
          </div>
        </div>
      </aside>
      <main id="main" className="main" tabIndex={-1}>
        <Page path={path} user={user} />
      </main>
      <Dialog open={passwordOpen} title="改密码" onClose={() => setPasswordOpen(false)}>
        {passwordOpen && <ChangePassword onDone={() => setPasswordOpen(false)} />}
      </Dialog>
    </div>
  );
}

function Page({ path, user }: { path: string; user: User }) {
  const admin = user.role === "admin";
  const adminOnly = (page: ReactNode) =>
    admin ? page : <Empty title="这个页面只有管理员能看">如果需要管理权限，请找管理员把你的账号设为管理员。</Empty>;
  switch (path) {
    case "/":
      return <OverviewPage key="me" admin={false} />;
    case "/tokens":
      return <TokensPage key="me" admin={false} />;
    case "/models":
      return <ModelsPage />;
    case "/logs":
      return <LogsPage key="me" admin={false} />;
    case "/admin":
      return adminOnly(<OverviewPage key="admin" admin />);
    case "/admin/users":
      return adminOnly(<UsersPage me={user} />);
    case "/admin/tokens":
      return adminOnly(<TokensPage key="admin" admin />);
    case "/admin/channels":
      return adminOnly(<ChannelsPage />);
    case "/admin/models":
      return adminOnly(<ModelPricesPage />);
    case "/admin/logs":
      return adminOnly(<LogsPage key="admin" admin />);
    default:
      return (
        <Empty title="没有这个页面">
          地址可能输错了。<Link to="/">回到概览</Link>
        </Empty>
      );
  }
}

function ChangePassword({ onDone }: { onDone: () => void }) {
  const [oldPassword, setOldPassword] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [again, setAgain] = useState("");
  const { busy, error, setError, run } = useAction();
  const toast = useToast();
  return (
    <form
      className="dialog-body form"
      onSubmit={async (event) => {
        event.preventDefault();
        if (newPassword !== again) {
          setError("两次输入的新密码不一样");
          return;
        }
        const ok = await run(async () => {
          await api.post("/api/me/password", { old_password: oldPassword, new_password: newPassword });
          return true;
        });
        if (ok) {
          toast("密码已修改，其他地方的登录已退出");
          onDone();
        }
      }}
    >
      <Field label="原密码">
        {(id) => (
          <input
            id={id}
            type="password"
            autoComplete="current-password"
            required
            autoFocus
            value={oldPassword}
            onChange={(e) => setOldPassword(e.target.value)}
          />
        )}
      </Field>
      <Field label="新密码" hint="至少 8 个字符。改完后，其他浏览器和设备上的登录会退出。">
        {(id) => (
          <input
            id={id}
            type="password"
            autoComplete="new-password"
            required
            minLength={8}
            maxLength={128}
            value={newPassword}
            onChange={(e) => setNewPassword(e.target.value)}
          />
        )}
      </Field>
      <Field label="再输一遍新密码">
        {(id) => (
          <input
            id={id}
            type="password"
            autoComplete="new-password"
            required
            value={again}
            onChange={(e) => setAgain(e.target.value)}
          />
        )}
      </Field>
      <FormError error={error} />
      <footer className="dialog-footer">
        <button type="button" className="button" onClick={onDone}>
          取消
        </button>
        <button type="submit" className="button button-primary" disabled={busy}>
          {busy ? "正在保存……" : "修改密码"}
        </button>
      </footer>
    </form>
  );
}

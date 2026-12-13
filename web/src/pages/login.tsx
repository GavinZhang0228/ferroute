// 登录页。

import { useState } from "react";
import { type User, api } from "../api";
import { FormError, RouteMark, useAction } from "../ui";

export function LoginPage({ onLogin }: { onLogin: (user: User) => void }) {
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const { busy, error, run } = useAction();

  return (
    <main className="login">
      <div className="login-panel">
        <p className="wordmark wordmark-large">
          <RouteMark size={30} />
          Ferroute
        </p>
        <p className="login-lede">公司内部的大模型接口。用管理员给你的账号登录，管理自己的令牌、查看用量。</p>
        <form
          className="form"
          onSubmit={async (event) => {
            event.preventDefault();
            const user = await run(() => api.post<User>("/api/login", { username, password }));
            if (user) onLogin(user);
          }}
        >
          <div className="field">
            <label htmlFor="login-username">用户名</label>
            <input
              id="login-username"
              autoComplete="username"
              required
              autoFocus
              value={username}
              onChange={(e) => setUsername(e.target.value)}
            />
          </div>
          <div className="field">
            <label htmlFor="login-password">密码</label>
            <input
              id="login-password"
              type="password"
              autoComplete="current-password"
              required
              value={password}
              onChange={(e) => setPassword(e.target.value)}
            />
          </div>
          <FormError error={error} />
          <button type="submit" className="button button-primary button-block" disabled={busy}>
            {busy ? "正在登录……" : "登录"}
          </button>
        </form>
        <p className="login-foot">没有账号或者忘了密码，请找管理员。</p>
      </div>
    </main>
  );
}

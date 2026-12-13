# 部署

用 Docker 把 Ferroute 部署到一台服务器上。部署好以后，渠道、厂商 key、模型价格、账号和令牌都在网页上管理。

## 需要准备

- 一台 Linux 服务器：装好 Docker 和 Docker Compose 插件，能访问厂商的 API，同事的电脑能连到它。第一次构建要在服务器上编译，内存建议 2GB 以上；内存不到 1GB 的服务器，见文末的[不用 Docker](#不用-docker小内存服务器)。
- 至少一家厂商的 API key（部署好以后在网页上填）。
- 要从公网访问的话，再准备一个解析到这台服务器的域名，用来自动申请 HTTPS 证书。

服务器上不需要装 Rust 和 Node。下面的命令都在项目的 `deploy` 目录下执行。

## 1. 放代码、填配置

把整个项目拷到服务器上（`git clone` 或 `scp -r` 都行），然后：

```bash
cd ferroute/deploy
cp .env.example .env && chmod 600 .env
cp config/config.example.toml config/config.toml
```

- `.env`：建议填上 `FERROUTE_SECRET_KEY`（用 `openssl rand -hex 32` 生成），它用来加密数据库里的厂商 key，见下面的[加密密钥](#加密密钥)。这个文件不要提交到代码仓库。
- `config/config.toml`：一般不用改。

## 2. 构建并启动

```bash
docker compose up -d --build
docker compose logs -f ferroute
```

看到"网关已启动"就好了，按 Ctrl-C 退出日志查看，不影响服务。第一次构建要下载依赖、编译网页和程序，可能要十几分钟；以后改了代码再构建会快很多。

## 3. 创建管理员

```bash
docker compose run --rm ferroute set-admin admin
```

会显示用户名和一个随机密码，只显示这一次。忘了管理员密码时，再执行一次这个命令就能重置。

## 4. 在网页上配置

用浏览器打开 `http://<服务器地址>:8080`（配了 HTTPS 就用域名），用上一步的账号登录：

1. 点左下角的「改密码」，换成自己的密码。
2. **渠道**：新建渠道，填厂商的接口地址（比如 `https://api.deepseek.com/v1`）和 API key，再写上这个渠道提供哪些模型：左边是同事调用时用的名字（比如 `deepseek/deepseek-flash`），右边是厂商那边的真实名字。保存后点「测试连接」。
3. **模型价格**：按厂商官网填每百万 token 的价格，用来算每次调用的花费。
4. **用户**：给同事建账号，把用户名和密码私下发给对方。同事登录后自己建令牌、看接入示例和用量。

网页上的改动马上生效，不用重启。

## 5. 验证

在网页的「令牌」页建一个令牌，然后：

```bash
curl http://<服务器地址>:8080/v1/models -H "Authorization: Bearer <令牌>"

curl http://<服务器地址>:8080/v1/chat/completions \
  -H "Authorization: Bearer <令牌>" \
  -H "Content-Type: application/json" \
  -d '{"model": "deepseek/deepseek-flash", "messages": [{"role": "user", "content": "你好"}]}'
```

能拿到回答就说明通了。把网页地址和 [user-guide.md](user-guide.md) 发给同事。

## HTTPS

令牌和登录密码都是明文传输的。只在可信的内网里用，可以先用上面的 HTTP；要从公网访问，必须上 HTTPS。

### 用自带的 Caddy（自动申请证书）

1. 把域名解析到这台服务器，并确认 80 和 443 端口能从公网访问。
2. 在 `.env` 里填写 `FERROUTE_DOMAIN=ai.example.com`。
3. 把 `compose.yaml` 里 ferroute 的端口改成 `"127.0.0.1:8080:8080"`，不让别人绕过 HTTPS 直接访问。
4. 启动：`docker compose --profile https up -d`

之后网页地址是 `https://ai.example.com`，接口地址是 `https://ai.example.com/v1`。

### 用公司现有的 Nginx

```nginx
location / {
    proxy_pass http://<服务器地址>:8080;
    proxy_http_version 1.1;
    proxy_set_header Host $host;                   # 网页的登录和修改要靠它判断是不是同一个网站
    proxy_set_header X-Forwarded-Proto $scheme;    # 让登录 cookie 带上 Secure
    proxy_buffering off;         # 流式输出要立刻转发
    proxy_read_timeout 600s;     # 不流式的长回答可能要好几分钟
    client_max_body_size 32m;    # 和 config.toml 里的 max_body_mb 一致
}
```

## 加密密钥

厂商的 API key 在数据库里是加密保存的，加密密钥按下面的顺序找：

1. 环境变量 `FERROUTE_SECRET_KEY`（64 位十六进制）；
2. 数据库旁边的 `secret.key` 文件，没有就在第一次启动时生成。

密钥丢了或者换了，已经保存的厂商 key 就解不开了（网页上会提示），要重新填。所以：

- 备份数据库的同时备份密钥，两者分开存放；
- 密钥用上以后不要再改。

## 日常操作

| 要做什么 | 怎么做 |
|---|---|
| 加渠道、改价格、建账号、停用令牌 | 网页上操作，马上生效 |
| 看谁用了多少、花了多少 | 网页的「总览」；命令行：`docker compose run --rm ferroute usage --days 30` |
| 管理员忘了密码 | `docker compose run --rm ferroute set-admin admin` |
| 备份数据库 | 见下面 |
| 看日志 | `docker compose logs -f ferroute` |
| 更新代码后重新部署 | `docker compose up -d --build` |
| 停止服务 | `docker compose down`（数据在数据卷里，不会删） |

改了 `config/config.toml` 或 `.env` 要重启：`docker compose restart ferroute`。

备份数据库（网关运行时也能做），再拷到当前目录：

```bash
docker compose exec ferroute ferroute --config /etc/ferroute/config.toml backup /var/lib/ferroute/backup.db
docker compose cp ferroute:/var/lib/ferroute/backup.db ./ferroute-$(date +%F).db
docker compose exec ferroute rm /var/lib/ferroute/backup.db
```

## 从旧版本升级

旧版本把渠道、价格、令牌写在 `config.toml` 里，用量记在 `usage.jsonl`。新版本第一次启动时会自动把它们导入数据库，各导一次：

- 渠道的 key 从原来的环境变量里读，导入时这些环境变量要还在；
- 每个令牌的使用者（`owner`）变成一个账号，没有密码，令牌照常能用；在网页的「用户」页设密码后就能登录；
- `usage.jsonl` 原样保留，确认导入无误后可以删掉。

导入以后，配置文件里的 `[[channels]]`、`[models]`、`[[tokens]]` 不再读取，可以删掉。

## 常见问题

**网页打开只有一行字"这个程序编译时没有带上网页"**：程序编译时没有找到 `web/dist`。用 Docker 构建会自动编译网页；自己用 cargo 编译的话，先在 `web` 目录执行 `npm ci && npm run build`。

**登录后一保存就提示"拒绝跨站请求"**：反向代理改了 `Host` 请求头。按上面 Nginx 的例子加上 `proxy_set_header Host $host;`。

**同事说请求直接断开，没有错误信息**：多半是请求体超过了 `max_body_mb`，比如放了很大的图片。超出不多时会收到 413 错误；超出很多时，客户端可能还没收到错误，连接就断开了。确实需要的话调大 `max_body_mb`，然后重启。

**服务器访问厂商要走代理**：在 `.env` 里加 `HTTPS_PROXY=http://代理地址:端口`。访问本机地址的渠道不会走代理。

**构建时拉不到镜像，或者下载依赖很慢**：用到的镜像都在 Docker Hub 上（node、rust、debian、caddy），国内服务器需要给 Docker 配置镜像加速或代理。构建时下载依赖也要走代理的话：`docker compose build --build-arg HTTPS_PROXY=http://代理地址:端口`。

**构建到一半被杀掉**：一般是内存不够。可以在 CPU 架构相同的另一台机器上构建好镜像，用 `docker save` 导出、`docker load` 导入。

## 不用 Docker（小内存服务器）

服务器内存不到 1GB 时，建议不装 Docker：在别的电脑上把程序编译好拷过去，用 systemd 托管，HTTPS 用系统软件源里的 Caddy。网关加 Caddy 一共只占几十 MB 内存。下面以 Ubuntu 24.04 为例，服务器上的命令用 root 执行。

**1. 编译**：在任何装了 Docker 的电脑上（Mac 也行，会模拟 x86），在项目目录执行：

```bash
docker build --platform linux/amd64 --target binary --output dist/linux-amd64 .
```

得到 `dist/linux-amd64/ferroute`，网页已经打包在里面。服务器是 ARM 的话，把两处 `amd64` 都换成 `arm64`。编出来的程序要求系统的 glibc 不低于 2.36（Debian 12、Ubuntu 22.10 及以后的版本都满足）。

**2. 拷到服务器**：

```bash
scp dist/linux-amd64/ferroute deploy/systemd/ferroute.service deploy/config/config.example.toml <服务器>:/tmp/
```

**3. 在服务器上安装**：

```bash
install -m 755 /tmp/ferroute /usr/local/bin/ferroute
useradd --system --no-create-home --shell /usr/sbin/nologin ferroute
install -d /etc/ferroute
install -m 644 /tmp/config.example.toml /etc/ferroute/config.toml
install -m 600 /dev/null /etc/ferroute/ferroute.env
echo "FERROUTE_SECRET_KEY=$(openssl rand -hex 32)" >> /etc/ferroute/ferroute.env
install -m 644 /tmp/ferroute.service /etc/systemd/system/
```

`/etc/ferroute/config.toml` 里把 `listen` 改成 `"127.0.0.1:8080"`，只让本机的 Caddy 访问。内存小的话把 `max_body_mb` 调低，比如 8。

**4. 启动并创建管理员**：

```bash
systemctl daemon-reload && systemctl enable --now ferroute
journalctl -u ferroute -n 5
sudo -u ferroute ferroute -c /etc/ferroute/config.toml set-admin admin
```

用 `sudo -u ferroute` 执行命令，数据库文件才不会变成 root 的，导致服务写不进去。

**5. HTTPS**：执行 `apt install caddy`，把 `/etc/caddy/Caddyfile` 改成下面这样（域名换成你的），再执行 `systemctl reload caddy`：

```
ai.example.com {
	reverse_proxy 127.0.0.1:8080 {
		flush_interval -1
	}
}
```

然后用浏览器打开域名登录，接着做上面的[第 4 步](#4-在网页上配置)。

日常操作：

| 要做什么 | 命令 |
|---|---|
| 管理员忘了密码 | `sudo -u ferroute ferroute -c /etc/ferroute/config.toml set-admin admin` |
| 看用量 | 网页的「总览」，或者 `sudo -u ferroute ferroute -c /etc/ferroute/config.toml usage --days 30` |
| 备份数据库 | `sudo -u ferroute ferroute -c /etc/ferroute/config.toml backup /var/lib/ferroute/backup-$(date +%F).db` |
| 看日志 | `journalctl -u ferroute -f` |
| 改了 config.toml 或 ferroute.env | `systemctl restart ferroute` |
| 更新程序 | 重新编译、拷过去，再执行 `install -m 755 /tmp/ferroute /usr/local/bin/ferroute && systemctl restart ferroute` |

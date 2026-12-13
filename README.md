# Ferroute

组织内部用的大模型 API 网关，用 Rust 写成。把多家厂商的 API 收拢到一个 OpenAI 兼容的入口，统一发令牌、做路由和故障切换、记录每个人的用量和花费。自带网页：同事登录后自己建令牌、看用量；管理员在网页上管理渠道、厂商 key、价格和账号。

部署后只有一个程序文件（网页打包在里面），数据存在一个 SQLite 文件里。1 核、500MB 内存的服务器就能跑。

## 能做什么

**转发**

- OpenAI 兼容入口：`POST /v1/chat/completions`（含流式）、`GET /v1/models`
- 透明转发：请求只改模型名；流式请求向厂商要用量数据用来记账，客户端没要的话，这段数据不转给客户端。其余参数和返回内容原样转发
- 一个模型挂多个渠道：按优先级和权重选渠道，失败自动换下一个；一个渠道可以填多个 key 轮流用
- 只在开始返回内容之前换渠道；400、413、422 这类请求本身的错误不重试，直接返回厂商的错误
- 令牌鉴权（`Authorization: Bearer` 和 `x-api-key` 都认），按账号和令牌限制能用的模型
- 支持跨域（CORS），网页里的客户端也能直接调用

**记账**

- 每次调用记一笔：谁、哪个令牌、哪个模型、哪个渠道、多少 token、多少钱、耗时和首字耗时
- 客户端中途断开、厂商中途出错、流式输出超时也都会结算；厂商没报用量时按内容估算并标记

**网页**

- 个人页：用量概览（每天的花费和 token、按模型和令牌分开）、令牌管理（明文只在创建时显示一次）、模型价格和接入示例、调用记录
- 管理页：所有人的用量、用户、全部令牌、渠道（可以测试连接）、模型价格、调用日志
- 账号密码登录（Argon2id），登录失败次数限制，防跨站请求；网页上的改动马上生效
- 厂商 key 用 AES-256-GCM 加密保存，网页上只显示开头和末尾几位

**运维**

- 命令行：`set-admin` 创建或重置管理员，`usage` 汇总用量，`backup` 在线备份数据库
- 优雅停机（等进行中的流式输出结束）
- Docker 镜像和 Compose 部署文件，可选 Caddy 自动申请 HTTPS 证书；也可以只导出程序，用 systemd 托管

## 本机试用（不需要真实的 API key）

需要 Rust（项目里的 `rust-toolchain.toml` 固定了版本，rustup 会自动安装）和 Node.js 22 以上。

```bash
# 编译网页
(cd web && npm ci && npm run build)

# 终端 1：启动模拟的厂商接口（http://127.0.0.1:9000/v1，模型名 echo）
cargo run -p ferroute --example mock_upstream

# 终端 2：创建管理员（记下显示的密码），再启动网关
cp config.example.toml config.toml
cargo run -p ferroute -- set-admin admin
cargo run -p ferroute
```

用浏览器打开 <http://127.0.0.1:8080> 登录，然后：

1. 「渠道」页新建渠道：接口地址填 `http://127.0.0.1:9000/v1`，key 随便填（比如 `sk-mock`），模型左边填 `mock/echo`、右边填 `echo`，保存后可以点「测试连接」。
2. 「令牌」页新建令牌，复制保存。
3. 调用：

```bash
curl -N http://127.0.0.1:8080/v1/chat/completions \
  -H "Authorization: Bearer <令牌>" \
  -H "Content-Type: application/json" \
  -d '{"model": "mock/echo", "stream": true, "messages": [{"role": "user", "content": "你好"}]}'
```

想看故障切换的话，再建一个优先级更高的渠道，地址填 `http://127.0.0.1:9000/flaky/v1`（永远返回 503），同样配上 `mock/echo`：每次调用会先失败一次，再自动换到正常的渠道，调用记录里能看到尝试了 2 次。

任何支持自定义 OpenAI 地址的工具都能接入：地址填 `http://<网关地址>/v1`，API key 填令牌。

改网页时可以在 `web` 目录运行 `npm run dev`，它会把接口请求转给本机 8080 端口的网关。

## 部署

用 Docker 部署到服务器，或者在小内存服务器上不装 Docker、用 systemd 托管，步骤见 [docs/deploy.md](docs/deploy.md)；发给同事的使用说明见 [docs/user-guide.md](docs/user-guide.md)。

## 代码结构

```text
crates/
├── protocol/    协议类型和解析：OpenAI 请求和响应、SSE 旁路观察、token 估算（纯函数，不碰网络）
├── auth/        令牌校验、模型权限、密码哈希
├── router/      渠道配置；按优先级和权重排出渠道尝试顺序；key 轮换
├── billing/     价格、用量记录；Ticket 和 MeteredStream 保证每个请求恰好记一笔账
├── providers/   渠道适配器：调用厂商接口，把失败分成"换渠道重试"和"直接返回"两类
└── store/       SQLite 存储：账号、会话、令牌、渠道（key 加密）、价格、用量；内存里的配置快照；旧版本数据导入
apps/ferroute/
├── src/         HTTP 服务和命令行；/v1 数据面、/api 控制台接口、网页静态文件
├── examples/    mock_upstream：模拟的厂商接口
└── tests/       端到端测试（wiremock 模拟厂商）和控制台接口测试
web/             网页（React + TypeScript + Vite），编译结果打包进程序
deploy/          Docker Compose 部署文件、配置模板、可选的 HTTPS 入口（Caddy）、systemd 服务文件
docs/            部署指南、给使用者的说明
Dockerfile       多阶段构建：编译网页和程序，运行镜像只有程序本身和 CA 证书；也可以只导出程序
```

依赖方向：`ferroute → providers/store → router/auth/billing → protocol`。业务规则在下层，下层不依赖 IO。

测试：`cargo test --workspace`；网页的类型检查：`cd web && npm run typecheck`。

## 还没做（大致按优先级）

- Anthropic Messages 协议（入站、出站、和 OpenAI 协议互转）
- 熔断：渠道连续失败后暂停一段时间；遇到 401、余额不足自动停用对应的 key
- 限流和预算：按令牌、账号或团队的 RPM、TPM、日/月预算
- SSO 登录；用量写 PostgreSQL，按部门出成本报表
- 每个渠道单独的出口代理；渠道成本价和内部结算价分开
- OpenTelemetry 链路追踪、Prometheus 指标（每个渠道的首字延迟、错误率、429 比例）
- 用 tiktoken-rs 替换现在的粗略 token 估算

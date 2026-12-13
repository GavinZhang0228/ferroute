-- 设置和内部标记（键值对），比如货币符号、旧配置是否已经导入
CREATE TABLE settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
) STRICT;

-- 账号。password_hash 为空表示还没设密码、不能登录网页（比如从旧配置文件导入的使用者）。
-- models 是允许调用的模型（JSON 数组），["*"] 表示全部
CREATE TABLE users (
    id            INTEGER PRIMARY KEY,
    username      TEXT NOT NULL UNIQUE COLLATE NOCASE,
    display_name  TEXT NOT NULL DEFAULT '',
    team          TEXT,
    role          TEXT NOT NULL DEFAULT 'user' CHECK (role IN ('admin', 'user')),
    password_hash TEXT,
    models        TEXT NOT NULL DEFAULT '["*"]',
    enabled       INTEGER NOT NULL DEFAULT 1,
    created_at    TEXT NOT NULL
) STRICT;

-- 网页登录的会话，只存 cookie 值的哈希。expires_at 是 Unix 时间（秒）
CREATE TABLE sessions (
    id_hash    TEXT PRIMARY KEY,
    user_id    INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    expires_at INTEGER NOT NULL
) STRICT;
CREATE INDEX sessions_user ON sessions (user_id);

-- 调 API 用的令牌，只存哈希，明文只在创建时显示一次。
-- models 可以在账号允许的范围里再收窄
CREATE TABLE tokens (
    id         INTEGER PRIMARY KEY,
    user_id    INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    key_hash   TEXT NOT NULL UNIQUE,
    key_hint   TEXT NOT NULL,
    models     TEXT NOT NULL DEFAULT '["*"]',
    enabled    INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL,
    UNIQUE (user_id, name)
) STRICT;

-- 渠道（一个上游账号）。keys 是加密后的 key 列表，models 是"对外模型名 → 上游模型名"（JSON 对象）
CREATE TABLE channels (
    id                    INTEGER PRIMARY KEY,
    name                  TEXT NOT NULL UNIQUE,
    protocol              TEXT NOT NULL DEFAULT 'openai_compat',
    base_url              TEXT NOT NULL,
    keys                  BLOB NOT NULL,
    priority              INTEGER NOT NULL DEFAULT 0,
    weight                INTEGER NOT NULL DEFAULT 1,
    models                TEXT NOT NULL DEFAULT '{}',
    response_timeout_secs INTEGER NOT NULL DEFAULT 600,
    idle_timeout_secs     INTEGER NOT NULL DEFAULT 300,
    enabled               INTEGER NOT NULL DEFAULT 1,
    created_at            TEXT NOT NULL,
    updated_at            TEXT NOT NULL
) STRICT;

-- 模型单价：每百万 token 的价格
CREATE TABLE prices (
    model           TEXT PRIMARY KEY,
    input_per_mtok  REAL NOT NULL,
    output_per_mtok REAL NOT NULL
) STRICT;

-- 用量明细，一次调用一行。user_id、token_id 不加外键：删掉账号以后历史用量还在
CREATE TABLE usage (
    id                INTEGER PRIMARY KEY,
    ts                TEXT NOT NULL,
    request_id        TEXT NOT NULL,
    user_id           INTEGER,
    token_id          INTEGER,
    token             TEXT NOT NULL,
    owner             TEXT NOT NULL,
    team              TEXT,
    model             TEXT NOT NULL,
    channel           TEXT,
    stream            INTEGER NOT NULL,
    outcome           TEXT NOT NULL,
    http_status       INTEGER NOT NULL,
    prompt_tokens     INTEGER NOT NULL,
    completion_tokens INTEGER NOT NULL,
    estimated         INTEGER NOT NULL,
    cost              REAL NOT NULL,
    attempts          INTEGER NOT NULL,
    latency_ms        INTEGER NOT NULL,
    ttft_ms           INTEGER,
    error             TEXT
) STRICT;
CREATE INDEX usage_ts ON usage (ts);
CREATE INDEX usage_user_ts ON usage (user_id, ts);
CREATE INDEX usage_token_ts ON usage (token_id, ts);

//! 测试用的网关：临时目录里的数据库，真实启动 HTTP 服务，用 wiremock 模拟上游。

#![allow(dead_code)] // 每个测试文件只用到其中一部分

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use billing::{Price, UsageRecord, UsageSink};
use ferroute::{AppState, Upstreams, build_app};
use serde_json::Value;
use store::channels::{self, ChannelInput};
use store::usage::{self, SqliteUsageSink, UsageFilter};
use store::users::{self, NewUser, Role};
use store::{Database, SecretKey, Snapshot, prices, tokens};
use wiremock::MockServer;

pub const ALICE_PASSWORD: &str = "alice-password";
pub const ADMIN_PASSWORD: &str = "admin-password";

/// 用量记录既写数据库，也留一份在内存里给测试检查。
pub struct TeeSink {
    memory: Mutex<Vec<UsageRecord>>,
    db: Arc<SqliteUsageSink>,
}

impl UsageSink for TeeSink {
    fn record(&self, record: UsageRecord) {
        self.memory.lock().unwrap().push(record.clone());
        self.db.record(record);
    }
}

pub struct TestGateway {
    pub base: String,
    /// alice 的令牌，只能用 test/chat
    pub key: String,
    pub client: reqwest::Client,
    pub db: Database,
    usage: Arc<TeeSink>,
    _dir: tempfile::TempDir,
}

impl TestGateway {
    /// 数据库里有：给出的渠道；test/chat 的价格（输入 1、输出 2）；
    /// 普通账号 alice（团队 platform）和她的令牌 alice-test；管理员 admin。
    /// `with_passwords` 为 false 时不设密码（算哈希要时间），只测 API 调用时用。
    pub async fn start_with(channels: Vec<ChannelInput>, with_passwords: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("ferroute.db")).unwrap();
        let secret = Arc::new(SecretKey::from_bytes(&[9; 32]));
        let hash = |password: &str| with_passwords.then(|| auth::password::hash(password));
        let (alice_hash, admin_hash) = (hash(ALICE_PASSWORD), hash(ADMIN_PASSWORD));
        let key = db
            .blocking(|c| {
                for channel in channels {
                    channels::create(c, &secret, channel)?;
                }
                prices::set(c, "test/chat", Price { input_per_mtok: 1.0, output_per_mtok: 2.0 })?;
                let alice = users::create(
                    c,
                    NewUser {
                        username: "alice".into(),
                        display_name: "爱丽丝".into(),
                        team: Some("platform".into()),
                        role: Role::User,
                        models: vec!["*".into()],
                        password_hash: alice_hash,
                    },
                )?;
                users::ensure_admin(c, "admin", admin_hash.as_deref().unwrap_or("no-password"))?;
                Ok(tokens::create(c, alice.id, "alice-test", vec!["test/chat".into()])?.key)
            })
            .unwrap();

        let (snapshot, _) = db.blocking(|c| Snapshot::load(c, &secret)).unwrap();
        let (db_sink, _writer) = SqliteUsageSink::start(&db).unwrap();
        let usage = Arc::new(TeeSink { memory: Mutex::default(), db: db_sink });
        let state =
            AppState::new(db.clone(), secret, snapshot, Upstreams::new(Duration::from_secs(5)).unwrap(), usage.clone());
        let app = build_app(state, 1024 * 1024);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await.unwrap()
        });
        // 测试客户端不走代理，免得受本机代理设置影响
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        Self { base: format!("http://{addr}"), key, client, db, usage, _dir: dir }
    }

    pub async fn start(channels: Vec<ChannelInput>) -> Self {
        Self::start_with(channels, false).await
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    pub async fn chat_with(&self, key: &str, body: Value) -> reqwest::Response {
        self.client
            .post(self.url("/v1/chat/completions"))
            .bearer_auth(key)
            .header("content-type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .unwrap()
    }

    pub async fn chat(&self, body: Value) -> reqwest::Response {
        self.chat_with(&self.key, body).await
    }

    pub fn records(&self) -> Vec<UsageRecord> {
        self.usage.memory.lock().unwrap().clone()
    }

    /// 等后台任务把用量写进数据库。
    pub async fn wait_for_usage(&self, count: u64) {
        for _ in 0..100 {
            let written = self.db.call(|c| Ok(usage::totals(c, &UsageFilter::default())?.requests)).await.unwrap();
            if written >= count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("等了 2 秒，用量还没写进数据库");
    }

    /// 登录，返回 cookie（`名字=值`）。
    pub async fn login(&self, username: &str, password: &str) -> String {
        let response =
            self.post_json("/api/login", None, &serde_json::json!({"username": username, "password": password})).await;
        assert_eq!(response.status(), 200, "登录失败：{}", response.text().await.unwrap());
        let cookie = response.headers()["set-cookie"].to_str().unwrap();
        cookie.split(';').next().unwrap().to_owned()
    }

    pub async fn get(&self, path: &str, cookie: Option<&str>) -> reqwest::Response {
        let mut request = self.client.get(self.url(path));
        if let Some(cookie) = cookie {
            request = request.header("cookie", cookie);
        }
        request.send().await.unwrap()
    }

    pub async fn send_json(
        &self,
        method: reqwest::Method,
        path: &str,
        cookie: Option<&str>,
        body: &Value,
    ) -> reqwest::Response {
        let mut request = self
            .client
            .request(method, self.url(path))
            .header("content-type", "application/json")
            .body(body.to_string());
        if let Some(cookie) = cookie {
            request = request.header("cookie", cookie);
        }
        request.send().await.unwrap()
    }

    pub async fn post_json(&self, path: &str, cookie: Option<&str>, body: &Value) -> reqwest::Response {
        self.send_json(reqwest::Method::POST, path, cookie, body).await
    }
}

/// 指向模拟上游的渠道：test/chat → real-model-{name}，test/other → other-{name}。
pub fn channel(name: &str, upstream: &MockServer, priority: i32) -> ChannelInput {
    ChannelInput {
        name: name.into(),
        base_url: format!("{}/v1", upstream.uri()),
        priority,
        weight: 1,
        models: BTreeMap::from([
            ("test/chat".into(), format!("real-model-{name}")),
            ("test/other".into(), format!("other-{name}")),
        ]),
        response_timeout_secs: 600,
        idle_timeout_secs: 300,
        enabled: true,
        keep_keys: vec![],
        add_keys: vec![format!("upstream-key-{name}")],
    }
}

pub async fn json_body(response: reqwest::Response) -> Value {
    let bytes = response.bytes().await.unwrap();
    serde_json::from_slice(&bytes).unwrap_or_else(|_| panic!("不是 JSON：{}", String::from_utf8_lossy(&bytes)))
}

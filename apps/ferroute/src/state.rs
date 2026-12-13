use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use arc_swap::ArcSwap;
use billing::UsageSink;
use store::{Database, SecretKey, Snapshot, StoreError};

use crate::console::LoginGuard;

/// 可以整体替换的配置快照。读取不加锁，替换时正在处理的请求继续用旧快照。
pub type SnapshotCell = Arc<ArcSwap<Snapshot>>;

#[derive(Clone)]
pub struct AppState {
    reloader: Reloader,
    pub(crate) upstreams: Upstreams,
    pub(crate) usage: Arc<dyn UsageSink>,
    pub(crate) login: Arc<LoginGuard>,
}

impl AppState {
    /// `snapshot` 是启动时从数据库读出的第一份快照。
    pub fn new(
        db: Database,
        secret: Arc<SecretKey>,
        snapshot: Snapshot,
        upstreams: Upstreams,
        usage: Arc<dyn UsageSink>,
    ) -> Self {
        let reloader = Reloader { db, secret, cell: Arc::new(ArcSwap::from_pointee(snapshot)) };
        Self { reloader, upstreams, usage, login: Arc::new(LoginGuard::default()) }
    }

    /// 当前的配置快照。
    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.reloader.cell.load_full()
    }

    /// 用来在别处（比如收到 SIGHUP 时）重新加载快照。
    pub fn reloader(&self) -> Reloader {
        self.reloader.clone()
    }

    pub(crate) fn db(&self) -> &Database {
        &self.reloader.db
    }

    pub(crate) fn secret(&self) -> Arc<SecretKey> {
        Arc::clone(&self.reloader.secret)
    }
}

/// 从数据库重新读出快照并替换。
///
/// 只持有数据库和快照，不持有用量写入端：停机时所有写入端都释放了，用量记录才能写完收尾。
#[derive(Clone)]
pub struct Reloader {
    db: Database,
    secret: Arc<SecretKey>,
    cell: SnapshotCell,
}

impl Reloader {
    pub async fn reload(&self) -> Result<(), StoreError> {
        let secret = Arc::clone(&self.secret);
        let (snapshot, warnings) = self.db.call(move |c| Snapshot::load(c, &secret)).await?;
        for warning in warnings {
            tracing::warn!("{warning}");
        }
        self.cell.store(Arc::new(snapshot));
        Ok(())
    }
}

/// 调用上游用的 HTTP 客户端。
///
/// 访问外部厂商时，按 HTTPS_PROXY 等环境变量或系统设置走代理；访问本机地址时一律直连。
/// 代理到不了网关所在机器的回环地址：比如 macOS 开着系统代理时，请求本机的模拟上游
/// 会被代理截走、返回 502。
#[derive(Clone)]
pub struct Upstreams {
    proxied: reqwest::Client,
    direct: reqwest::Client,
}

impl Upstreams {
    /// `connect_timeout` 只限制建立连接的时间；等响应和流式空闲的超时按渠道配置，见 providers 和 billing。
    pub fn new(connect_timeout: Duration) -> reqwest::Result<Self> {
        Self::build(connect_timeout, None)
    }

    /// `proxy` 只在测试里用：指定一个代理，代替环境变量和系统设置。
    fn build(connect_timeout: Duration, proxy: Option<reqwest::Proxy>) -> reqwest::Result<Self> {
        let builder =
            || reqwest::Client::builder().connect_timeout(connect_timeout).pool_idle_timeout(Duration::from_secs(90));
        let mut proxied = builder();
        if let Some(proxy) = proxy {
            proxied = proxied.proxy(proxy);
        }
        Ok(Self { proxied: proxied.build()?, direct: builder().no_proxy().build()? })
    }

    pub(crate) fn for_base_url(&self, base_url: &str) -> &reqwest::Client {
        if is_loopback(base_url) { &self.direct } else { &self.proxied }
    }
}

fn is_loopback(base_url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(base_url) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host == "localhost" || host.ends_with(".localhost") || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_loopback_upstreams() {
        let loopback =
            ["http://127.0.0.1:9000/v1", "http://localhost:9000/v1", "http://[::1]:9000/v1", "http://127.0.0.2"];
        for url in loopback {
            assert!(is_loopback(url), "{url}");
        }
        for url in ["https://api.deepseek.com/v1", "http://10.0.0.8:8000/v1", "http://192.168.1.2/v1", "not a url"] {
            assert!(!is_loopback(url), "{url}");
        }
    }

    #[tokio::test]
    async fn loopback_upstreams_bypass_the_proxy() {
        // 配一个连不上的代理：走代理的请求一定失败
        let dead_proxy = reqwest::Proxy::all("http://127.0.0.1:9").unwrap();
        let upstreams = Upstreams::build(Duration::from_secs(2), Some(dead_proxy)).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let app = axum::Router::new().route("/", axum::routing::get(|| async { "ok" }));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let response = upstreams.for_base_url(&url).get(&url).send().await.expect("本机上游要直连");
        assert_eq!(response.text().await.unwrap(), "ok");
        assert!(upstreams.proxied.get(&url).send().await.is_err(), "对照：同一个地址走代理会失败");
    }
}

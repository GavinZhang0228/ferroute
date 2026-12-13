//! 登录保护：同一个 IP 短时间内输错太多次就先锁住；限制同时算密码哈希的数量。

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::Semaphore;

/// 15 分钟内同一个 IP 最多输错 10 次。
const WINDOW: Duration = Duration::from_secs(15 * 60);
const MAX_FAILURES: u32 = 10;
/// 同时算哈希的上限：一次 Argon2 要用约 19MB 内存，小内存服务器上不能放开。
const HASHING_PERMITS: usize = 2;

pub(crate) struct LoginGuard {
    failures: Mutex<HashMap<IpAddr, Failures>>,
    hashing: Semaphore,
}

struct Failures {
    count: u32,
    since: Instant,
}

impl Default for LoginGuard {
    fn default() -> Self {
        Self { failures: Mutex::new(HashMap::new()), hashing: Semaphore::new(HASHING_PERMITS) }
    }
}

impl LoginGuard {
    /// 这个 IP 现在能不能尝试登录；被锁住时返回还要等多久。
    pub(crate) fn check(&self, ip: IpAddr) -> Result<(), Duration> {
        let failures = self.failures.lock().unwrap_or_else(PoisonError::into_inner);
        match failures.get(&ip) {
            Some(f) if f.count >= MAX_FAILURES && f.since.elapsed() < WINDOW => Err(WINDOW - f.since.elapsed()),
            _ => Ok(()),
        }
    }

    pub(crate) fn failed(&self, ip: IpAddr) {
        let mut failures = self.failures.lock().unwrap_or_else(PoisonError::into_inner);
        if failures.len() > 10_000 {
            failures.retain(|_, f| f.since.elapsed() < WINDOW);
        }
        let entry = failures.entry(ip).or_insert(Failures { count: 0, since: Instant::now() });
        if entry.since.elapsed() >= WINDOW {
            *entry = Failures { count: 0, since: Instant::now() };
        }
        entry.count += 1;
    }

    pub(crate) fn succeeded(&self, ip: IpAddr) {
        self.failures.lock().unwrap_or_else(PoisonError::into_inner).remove(&ip);
    }

    /// 在阻塞线程里算密码哈希，同时最多算几个。
    pub(crate) async fn hashing<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static) -> T {
        let _permit = self.hashing.acquire().await.expect("信号量不会被关闭");
        tokio::task::spawn_blocking(work).await.expect("算密码哈希不会 panic")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locks_an_ip_after_too_many_failures() {
        let guard = LoginGuard::default();
        let (a, b): (IpAddr, IpAddr) = ("10.0.0.1".parse().unwrap(), "10.0.0.2".parse().unwrap());
        for _ in 0..MAX_FAILURES {
            assert!(guard.check(a).is_ok());
            guard.failed(a);
        }
        assert!(guard.check(a).is_err());
        assert!(guard.check(b).is_ok(), "别的 IP 不受影响");
        guard.succeeded(a);
        assert!(guard.check(a).is_ok());
    }
}

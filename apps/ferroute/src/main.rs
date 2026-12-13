use std::io::IsTerminal;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use anyhow::Context;
use clap::{Args, Parser, Subcommand};
use ferroute::{AppState, Reloader, Upstreams, build_app};
use store::usage::{self, SqliteUsageSink, Totals, UsageFilter};
use store::{Database, GatewayConfig, KeySource, SECRET_KEY_ENV, SecretKey, Snapshot, settings, users};
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(name = "ferroute", version, about = "大模型 API 网关")]
struct Cli {
    /// 配置文件路径
    #[arg(short, long, global = true, default_value = "config.toml")]
    config: PathBuf,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// 启动网关（默认）
    Serve,
    /// 创建管理员账号，或者把已有账号设为管理员，并生成一个新的随机密码（只显示这一次）。
    /// 第一次部署后用它创建管理员；忘记管理员密码时也用它重置
    SetAdmin(SetAdminArgs),
    /// 汇总用量：每个人在每个模型上的请求数、token 数和费用
    Usage(UsageArgs),
    /// 把数据库备份到一个新文件，网关运行时也能用。厂商 key 的加密密钥要另外备份
    Backup(BackupArgs),
}

#[derive(Args)]
struct BackupArgs {
    /// 备份文件的路径，这个文件不能已经存在
    file: PathBuf,
}

#[derive(Args)]
struct SetAdminArgs {
    /// 用户名，比如 admin
    username: String,
}

#[derive(Args)]
struct UsageArgs {
    /// 只统计最近多少天，默认统计全部
    #[arg(long)]
    days: Option<u64>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.command {
        None | Some(Command::Serve) => serve(&cli.config).await,
        Some(Command::SetAdmin(args)) => set_admin(&cli.config, &args.username),
        Some(Command::Usage(args)) => usage(&cli.config, args.days),
        Some(Command::Backup(args)) => backup(&cli.config, &args.file),
    }
}

async fn serve(config_path: &Path) -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        // 输出到 docker logs、journald 或文件时不带颜色控制符
        .with_ansi(std::io::stdout().is_terminal())
        .init();

    let config = load_config(config_path)?;
    let db = open_database(&config)?;
    let secret = Arc::new(load_secret_key(&config)?);
    import_legacy(&db, &secret, &config)?;

    let (snapshot, warnings) = db.blocking(|c| Snapshot::load(c, &secret)).context("从数据库读取配置失败")?;
    for warning in warnings {
        tracing::warn!("{warning}");
    }
    for model in snapshot.unpriced_models() {
        tracing::warn!("模型 {model} 没有设置价格，用量会按 0 计费");
    }
    if !db.blocking(|c| users::has_usable_admin(c))? {
        tracing::warn!("还没有管理员账号：运行 `ferroute set-admin <用户名>` 创建，然后用浏览器打开网关的地址登录");
    }

    // 访问厂商时会读取 HTTPS_PROXY 等环境变量，需要走公司出口代理时可以直接用；访问本机地址时不走代理。
    let upstreams =
        Upstreams::new(Duration::from_secs(config.server.connect_timeout_secs)).context("创建 HTTP 客户端失败")?;
    let (usage_sink, usage_writer) = SqliteUsageSink::start(&db).context("启动用量写入任务失败")?;

    let (models, tokens) = (snapshot.router.models().len(), snapshot.auth.len());
    let state = AppState::new(db, secret, snapshot, upstreams, usage_sink);
    spawn_reload_on_sighup(state.reloader());

    let app = build_app(state, config.server.max_body_mb * 1024 * 1024);
    let listener = tokio::net::TcpListener::bind(&config.server.listen)
        .await
        .with_context(|| format!("监听 {} 失败", config.server.listen))?;
    tracing::info!(listen = %config.server.listen, models, tokens, "网关已启动");

    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    // 所有连接都结束了，用量写入端也都释放了，等后台任务把剩下的记录写完
    if tokio::time::timeout(Duration::from_secs(10), usage_writer).await.is_err() {
        tracing::warn!("等待用量记录写完超时");
    }
    tracing::info!("网关已停止");
    Ok(())
}

fn load_config(path: &Path) -> anyhow::Result<GatewayConfig> {
    GatewayConfig::load(path).with_context(|| format!("加载配置 {} 失败", path.display()))
}

fn open_database(config: &GatewayConfig) -> anyhow::Result<Database> {
    let path = &config.database.path;
    Database::open(path).with_context(|| format!("打开数据库 {} 失败", path.display()))
}

/// 渠道 key 的加密密钥：环境变量优先，没有就用数据库旁边的 secret.key（没有就生成）。
fn load_secret_key(config: &GatewayConfig) -> anyhow::Result<SecretKey> {
    let file = config.database.secret_key_file();
    let (secret, source) = SecretKey::load(std::env::var(SECRET_KEY_ENV).ok(), &file)
        .with_context(|| format!("读取渠道 key 的加密密钥失败（环境变量 {SECRET_KEY_ENV} 或 {}）", file.display()))?;
    match source {
        KeySource::Env => tracing::info!("渠道 key 的加密密钥来自环境变量 {SECRET_KEY_ENV}"),
        KeySource::File => tracing::info!("渠道 key 的加密密钥来自 {}", file.display()),
        KeySource::Generated => tracing::warn!(
            "生成了渠道 key 的加密密钥 {}：请和数据库分开备份，丢了它，已保存的 key 要重新填写",
            file.display()
        ),
    }
    Ok(secret)
}

/// 从旧版本升级：把配置文件里的渠道、价格、令牌和旧用量日志导入数据库，各导一次。
fn import_legacy(db: &Database, secret: &SecretKey, config: &GatewayConfig) -> anyhow::Result<()> {
    let report = db
        .blocking(|c| store::import::legacy_config(c, secret, config, |name| std::env::var(name).ok()))
        .context("把配置文件里的渠道、价格和令牌导入数据库失败")?;
    match report {
        Some(report) if config.has_legacy_data() => {
            tracing::info!(
                "已把配置文件里的 {} 个渠道、{} 个模型价格、{} 个令牌导入数据库（新建了 {} 个账号）。\
                 以后在网页上管理，配置文件里的这几段可以删掉",
                report.channels,
                report.prices,
                report.tokens,
                report.users
            );
            for skipped in report.skipped {
                tracing::warn!("没有导入：{skipped}");
            }
        }
        None if config.has_legacy_data() => tracing::warn!(
            "配置文件里的 [[channels]]、[models]、[[tokens]] 已经导入过数据库，现在不再读取，可以删掉；请在网页上管理"
        ),
        _ => {}
    }

    let path = &config.usage_log.path;
    let report = db
        .blocking(|c| store::import::legacy_usage_log(c, path))
        .with_context(|| format!("导入旧用量日志 {} 失败", path.display()))?;
    if let Some(report) = report.filter(|r| r.records > 0 || r.skipped_lines > 0) {
        tracing::info!(
            "已把旧用量日志 {} 里的 {} 条记录导入数据库（{} 行解析不了，跳过）。原文件没有改动，确认无误后可以删掉",
            path.display(),
            report.records,
            report.skipped_lines
        );
    }
    Ok(())
}

fn set_admin(config_path: &Path, username: &str) -> anyhow::Result<()> {
    let config = load_config(config_path)?;
    let db = open_database(&config)?;
    let password = auth::password::generate();
    let hash = auth::password::hash(&password);
    let (user, created) = db.blocking(|c| users::ensure_admin(c, username, &hash))?;
    let action = if created { "创建了管理员账号" } else { "已把账号设为管理员并重置了密码" };
    println!("{action}：\n  用户名  {}\n  密码    {password}\n", user.username);
    println!("密码只显示这一次。用浏览器打开网关的地址登录，登录后点「改密码」换成自己的。");
    Ok(())
}

fn usage(config_path: &Path, days: Option<u64>) -> anyhow::Result<()> {
    let config = load_config(config_path)?;
    if !config.database.path.exists() {
        println!("还没有用量记录（数据库 {} 不存在）。", config.database.path.display());
        return Ok(());
    }
    let db = open_database(&config)?;
    let from = days.map(|days| {
        let since = SystemTime::now() - Duration::from_secs(days.saturating_mul(24 * 3600));
        humantime::format_rfc3339_millis(since).to_string()
    });
    let filter = UsageFilter { from, ..Default::default() };
    let (rows, total, currency) = db.blocking(|c| {
        Ok((usage::by_user_and_model(c, &filter)?, usage::totals(c, &filter)?, settings::currency(c)?))
    })?;
    if total.requests == 0 {
        println!("还没有用量记录。");
        return Ok(());
    }
    print!("{}", format_usage(&rows, &total, &currency));
    Ok(())
}

fn backup(config_path: &Path, file: &Path) -> anyhow::Result<()> {
    let config = load_config(config_path)?;
    let db = open_database(&config)?;
    backup_database(&db, file)?;
    println!("已把数据库备份到 {}。", file.display());
    println!(
        "数据库里的厂商 key 是加密的，恢复时还要用同一个加密密钥（环境变量 {SECRET_KEY_ENV} 或 {}），请一起备份、分开存放。",
        config.database.secret_key_file().display()
    );
    Ok(())
}

/// 用 SQLite 的 VACUUM INTO 拷一份一致的快照，网关正在写也没关系。
fn backup_database(db: &Database, file: &Path) -> anyhow::Result<()> {
    anyhow::ensure!(!file.exists(), "{} 已经存在，换一个文件名", file.display());
    let target = file.to_string_lossy().into_owned();
    db.blocking(|c| {
        c.execute("VACUUM INTO ?1", [&target])?;
        Ok(())
    })
    .with_context(|| format!("备份到 {} 失败", file.display()))
}

/// 用量表格。中文按两个字符宽对齐。
fn format_usage(rows: &[(String, String, Totals)], total: &Totals, currency: &str) -> String {
    let header = ["使用者", "模型", "请求", "失败", "输入 token", "输出 token", "费用"];
    let line = |who: &str, model: &str, t: &Totals| {
        [
            who.to_owned(),
            model.to_owned(),
            t.requests.to_string(),
            t.failed.to_string(),
            t.prompt_tokens.to_string(),
            t.completion_tokens.to_string(),
            format!("{currency}{:.4}", t.cost),
        ]
    };
    let mut table: Vec<[String; 7]> = vec![header.map(str::to_owned)];
    table.extend(rows.iter().map(|(who, model, totals)| line(who, model, totals)));
    table.push(line("合计", "", total));

    let mut widths = [0usize; 7];
    for row in &table {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(display_width(cell));
        }
    }
    let mut out = String::new();
    for row in &table {
        let cells: Vec<String> = row
            .iter()
            .zip(widths)
            .enumerate()
            .map(|(i, (cell, width))| {
                let pad = " ".repeat(width - display_width(cell));
                // 前两列左对齐，数字右对齐
                if i < 2 { format!("{cell}{pad}") } else { format!("{pad}{cell}") }
            })
            .collect();
        out.push_str(cells.join("  ").trim_end());
        out.push('\n');
    }
    out
}

fn display_width(text: &str) -> usize {
    text.chars()
        .map(|c| {
            let wide = matches!(c as u32, 0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF
                | 0xFE30..=0xFE4F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6);
            if wide { 2 } else { 1 }
        })
        .sum()
}

/// Ctrl-C 或 SIGTERM 触发优雅停机：不再接新请求，等进行中的流式输出结束。
/// 部署到 K8s 时，terminationGracePeriodSeconds 要设得比最长的输出还长。
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut sigterm) => {
                sigterm.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }
    tracing::info!("收到退出信号，等待进行中的请求结束……");
}

/// 收到 SIGHUP 时从数据库重新读一遍配置。网页上的改动本来就马上生效，
/// 这个用在直接改了数据库、或者用命令行改了账号之后。
#[cfg(unix)]
fn spawn_reload_on_sighup(reloader: Reloader) {
    use tokio::signal::unix::{SignalKind, signal};
    tokio::spawn(async move {
        let Ok(mut hangup) = signal(SignalKind::hangup()) else {
            tracing::warn!("无法监听 SIGHUP，重新加载不可用");
            return;
        };
        while hangup.recv().await.is_some() {
            match reloader.reload().await {
                Ok(()) => tracing::info!("已从数据库重新加载配置"),
                Err(error) => tracing::error!(%error, "重新加载失败，继续使用旧配置"),
            }
        }
    });
}

#[cfg(not(unix))]
fn spawn_reload_on_sighup(_reloader: Reloader) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backs_up_a_live_database() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("ferroute.db")).unwrap();
        db.blocking(|c| users::ensure_admin(c, "admin", "hash")).unwrap();
        let file = dir.path().join("backup.db");
        backup_database(&db, &file).unwrap();
        let copy = Database::open(&file).unwrap();
        assert!(copy.blocking(|c| users::find_by_username(c, "admin")).unwrap().is_some());
        assert!(backup_database(&db, &file).is_err(), "不覆盖已有的文件");
    }

    #[test]
    fn formats_a_usage_table() {
        let totals = Totals { requests: 3, failed: 1, prompt_tokens: 1200, completion_tokens: 300, cost: 0.0123 };
        let rows = vec![("张三".to_owned(), "deepseek/deepseek-flash".to_owned(), totals.clone())];
        let table = format_usage(&rows, &totals, "¥");
        let lines: Vec<&str> = table.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[1].starts_with("张三    deepseek/deepseek-flash"), "{table}");
        assert!(lines[2].starts_with("合计"), "{table}");
        assert!(lines[2].ends_with("¥0.0123"), "{table}");
        let widths: Vec<usize> = lines.iter().map(|l| display_width(l)).collect();
        assert!(widths.windows(2).all(|w| w[0] == w[1]), "每行一样宽：{table}");
    }
}

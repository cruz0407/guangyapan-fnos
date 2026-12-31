mod auth;
mod cli;
mod config;
mod crypto;
mod integration;
mod speed;
mod static_assets;
// Generated snapshot is checked in so Cargo never needs a Node runtime.
mod static_assets_next;
mod transfer_host;
mod transfers;
mod update;
mod web;

use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::{env, io, path::PathBuf};
use tokio::{net::TcpListener, signal};

fn port(value: Option<&str>) -> Result<u16, std::num::ParseIntError> {
    value.unwrap_or("8998").trim().parse()
}

/// Default listen address is LAN-reachable `0.0.0.0`, matching the archived
/// Python `run_server` behaviour (fnOS desktop icon, phone and LAN browsers can
/// connect). `BIND_ADDR` allows an explicit override (e.g. `127.0.0.1` for
/// isolated tests); it only selects the bind interface and never disables web
/// authentication or the outbound rustls TLS checks.
const DEFAULT_BIND_ADDR: &str = "0.0.0.0";

fn bind_ip(value: Option<&str>) -> Result<IpAddr, String> {
    let raw = match value {
        Some(text) if !text.trim().is_empty() => text.trim(),
        _ => DEFAULT_BIND_ADDR,
    };
    raw.parse::<IpAddr>()
        .map_err(|_| format!("无效的 BIND_ADDR 监听地址: {raw}"))
}

#[cfg(unix)]
async fn shutdown() -> io::Result<()> {
    use signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate())?;
    tokio::select! {
        result = signal::ctrl_c() => result,
        _ = term.recv() => Ok(()),
    }
}

#[cfg(not(unix))]
async fn shutdown() -> io::Result<()> {
    signal::ctrl_c().await
}

fn default_config() -> PathBuf {
    config::resolve_config_path(
        env::var("CONFIG_PATH").ok().as_deref(),
        env::var_os("TRIM_PKGVAR").map(PathBuf::from).as_deref(),
    )
}

fn error_line(error: &dyn std::error::Error) -> String {
    format!("Error: {error}")
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let (listen_port, explicit) = match cli::parse() {
        cli::Command::Server {
            port: requested,
            config,
        } => {
            let listen_port = match requested {
                Some(number) => number,
                None => match env::var("PORT") {
                    Ok(value) => port(Some(&value))?,
                    Err(env::VarError::NotPresent) => port(None)?,
                    Err(err) => return Err(err.into()),
                },
            };
            (listen_port, config)
        }
        cli::Command::UpdateWorker {
            action,
            version,
            fingerprint,
            state_dir,
        } => {
            return update::run_worker(
                &action,
                version.as_deref(),
                fingerprint.as_deref(),
                state_dir.as_deref(),
            )
            .await
            .map_err(|message| std::io::Error::other(message).into());
        }
        command => {
            let store = config::ConfigStore::initialize(default_config())?;
            return cli::run(command, store).await;
        }
    };
    let config_path = explicit
        .filter(|path| !path.as_os_str().is_empty() && path.as_os_str() != "config.json")
        .unwrap_or_else(default_config);
    let store = config::ConfigStore::initialize(config_path)?;
    let config_display = store.path().to_path_buf();
    let download_dir = web::effective_download_dir(store.data());
    // D46/G-05: legacy startup calls `fix_permissions(download_dir)`.
    guangyapan_hash::host_env::fix_permissions(&download_dir);
    // D44 P2: one shared LogStore for the whole Web host (local_admin, transfer
    // scheduler, STRM runtime, settings/web-auth events).
    let log_dir = config_display
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(std::path::Path::to_path_buf);
    let logs = match log_dir {
        Some(dir) => guangyapan_hash::local_admin::LogStore::with_log_dir(&dir),
        None => guangyapan_hash::local_admin::LogStore::new(),
    };
    let now = std::time::SystemTime::now();
    for dir in transfers::cleanup_dirs(&download_dir) {
        let _ = transfers::cleanup_stale_upload_temps(&dir, now);
    }
    let config = Arc::new(Mutex::new(store));
    // D80 H1: one shared cloud client/session for the entire process so Web
    // login/logout and token rotation update downloads, uploads and paired
    // integration without a service restart.
    let revocations_path = config_display.with_file_name("web_session_revocations.json");
    let shared_cloud = transfer_host::create_shared_cloud_client(&config);
    let transfers = transfer_host::persistent_scheduler_with_logs_and_cloud(
        config.clone(),
        logs.clone(),
        shared_cloud.clone(),
    );
    let state = Arc::new(web::AppState {
        config,
        auth: Mutex::new(web::AuthRuntime::with_store(Some(revocations_path))),
        integration: web::IntegrationRuntime::new(),
        transfers,
        cloud: shared_cloud,
        update_gate: tokio::sync::Mutex::new(()),
        logs,
    });
    web::initialize_integration(state.clone()).await;
    update::resume_after_restart();
    let bind_addr = match env::var("BIND_ADDR") {
        Ok(value) => bind_ip(Some(&value))?,
        Err(env::VarError::NotPresent) => bind_ip(None)?,
        Err(err) => return Err(err.into()),
    };
    let listener = TcpListener::bind(SocketAddr::new(bind_addr, listen_port)).await?;
    // D46/G-02: expose the effective listen port (FPK package sets PORT=8999)
    // so default STRM base URLs use the port actually serving this process.
    let effective_port = listener.local_addr()?.port();
    guangyapan_hash::host_env::set_runtime_port(effective_port);
    eprintln!(
        "Web listening on {}; config: {}",
        listener.local_addr()?,
        config_display.display()
    );
    let (stop, stopped) = tokio::sync::oneshot::channel();
    // D46/G-13: provide peer addresses so web-auth throttling keys on the real
    // client IP instead of the hard-coded 127.0.0.1.
    let app = web::routes(state).into_make_service_with_connect_info::<SocketAddr>();
    let server = axum::serve(listener, app).with_graceful_shutdown(async {
        let _ = stopped.await;
    });
    let server = std::future::IntoFuture::into_future(server);
    tokio::pin!(server);
    tokio::select! {
        result = &mut server => result?,
        signal = shutdown() => {
            let _ = stop.send(());
            signal?;
            server.await?;
        }
    }
    Ok(())
}

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("{}", error_line(error.as_ref()));
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[tokio::test]
    async fn missing_account_fails_without_network_or_publication() {
        let dir = tempfile::tempdir().unwrap();
        let store = config::ConfigStore::initialize(dir.path().join("config.json")).unwrap();
        let scheduler = transfer_host::scheduler(Arc::new(Mutex::new(store)));
        let id = scheduler.enqueue("file", "out.bin", dir.path().to_str().unwrap(), 1);
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                let snapshot = scheduler.snapshot();
                if snapshot[&id]["status"] == "failed" {
                    assert_eq!(
                        snapshot[&id]["error"],
                        "未能获取到下载直链 (请检查网盘账号或文件是否存在)"
                    );
                    assert_eq!(snapshot[&id]["errorCode"], "DOWNLOAD_URL_MISSING");
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(!dir.path().join("out.bin").exists());
    }

    #[test]
    fn default_port_without_binding() {
        assert_eq!(port(None).unwrap(), 8998);
    }

    #[test]
    fn explicit_port_and_invalid_input() {
        assert_eq!(port(Some(" 12345 ")).unwrap(), 12345);
        assert!(port(Some("65536")).is_err());
        assert!(port(Some("bad")).is_err());
    }

    #[test]
    fn default_bind_is_lan_reachable_unspecified() {
        assert_eq!(bind_ip(None).unwrap(), IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        assert_eq!(
            bind_ip(Some("  ")).unwrap(),
            IpAddr::V4(Ipv4Addr::UNSPECIFIED)
        );
    }

    #[test]
    fn bind_addr_override_loopback_and_invalid() {
        assert_eq!(
            bind_ip(Some(" 127.0.0.1 ")).unwrap(),
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        );
        assert_eq!(
            bind_ip(Some("::1")).unwrap(),
            IpAddr::V6(Ipv6Addr::LOCALHOST)
        );
        assert!(bind_ip(Some("not-an-ip")).is_err());
        assert!(bind_ip(Some("localhost")).is_err());
    }

    /// D64: Unix/fnOS (and Linux CI) still prove the default unspecified
    /// listener accepts loopback connections.  Windows skips this real bind so
    /// `cargo test` never opens a 0.0.0.0 socket there (Windows Firewall prompts
    /// for every freshly built test binary); the pure `bind_ip(None)` contract
    /// stays asserted on all platforms.
    #[cfg(not(windows))]
    #[tokio::test]
    async fn unspecified_listener_accepts_loopback_connections() {
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        assert!(addr.ip().is_unspecified());
        let connect = tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, addr.port()));
        let accept = listener.accept();
        let (client, _server) = tokio::join!(connect, accept);
        client.expect("0.0.0.0 listener must accept loopback connections");
        _server.expect("listener must accept");
    }

    /// D64: Windows keeps the default-address contract as a pure assertion
    /// only and exercises a loopback listener instead of binding 0.0.0.0.
    #[cfg(windows)]
    #[tokio::test]
    async fn windows_default_bind_is_pure_and_loopback_listener_works() {
        assert_eq!(bind_ip(None).unwrap(), IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        let bind_addr = bind_ip(Some("127.0.0.1")).unwrap();
        let listener = TcpListener::bind(SocketAddr::new(bind_addr, 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        assert_eq!(addr.ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert!(!addr.ip().is_unspecified());
        let connect = tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, addr.port()));
        let accept = listener.accept();
        let (client, _server) = tokio::join!(connect, accept);
        client.expect("loopback listener must accept loopback connections");
        _server.expect("listener must accept");
    }

    #[tokio::test]
    async fn loopback_override_binds_only_loopback() {
        let bind_addr = bind_ip(Some("127.0.0.1")).unwrap();
        let listener = TcpListener::bind(SocketAddr::new(bind_addr, 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        assert_eq!(addr.ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert!(!addr.ip().is_unspecified());
    }

    #[test]
    fn explicit_path_wins() {
        let expected = "custom/config.json";
        assert_eq!(
            config::resolve_config_path(Some(" custom/config.json "), Some(&std::env::temp_dir()))
                .to_string_lossy(),
            expected
        );
        assert_eq!(
            &config::resolve_config_path(Some(" custom/config.json "), Some(&std::env::temp_dir())),
            &PathBuf::from(expected)
        );
    }

    #[test]
    fn blank_path_uses_pkgvar() {
        let dir = std::env::temp_dir();
        let base = dir.to_string_lossy().replace('\\', "/");
        let expected = format!("{}/config.json", base.trim_end_matches('/'));
        assert_eq!(
            config::resolve_config_path(Some(" "), Some(&dir)).to_string_lossy(),
            expected
        );
    }

    #[test]
    fn top_level_errors_use_display_and_keep_redaction() {
        let isolation = guangyapan_hash::cloud::CloudError::Isolation;
        let line = error_line(&isolation);
        assert!(line.starts_with("Error: Isolation"));
        assert!(line.contains("需要回环代理与独立 TLS 信任证书"));

        let api = guangyapan_hash::cloud::CloudError::Api("[redacted]".to_owned());
        let line = error_line(&api);
        assert!(line.contains("[redacted]"));
        assert!(!line.contains("Api("));
        assert!(!line.contains("\"[redacted]\""));

        let http = guangyapan_hash::cloud::CloudError::Http(404);
        assert_eq!(error_line(&http), "Error: 云端 HTTP 404");

        let boxed: Box<dyn std::error::Error> = "HTTP 404".into();
        assert_eq!(error_line(boxed.as_ref()), "Error: HTTP 404");

        let parse = port(Some("bad")).unwrap_err();
        let line = error_line(&parse);
        assert!(!line.contains("ParseIntError"));
        assert!(line.starts_with("Error: "));
    }
}

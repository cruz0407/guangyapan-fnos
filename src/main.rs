mod auth;
mod config;
mod crypto;
mod integration;
mod static_assets;
mod transfers;
mod web;

use std::sync::{Arc, Mutex};
use std::{env, io, net::Ipv4Addr, path::PathBuf};
use tokio::{net::TcpListener, signal};

fn port(value: Option<&str>) -> Result<u16, std::num::ParseIntError> {
    value.unwrap_or("8998").trim().parse()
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

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let value = match env::var("PORT") {
        Ok(value) => Some(value),
        Err(env::VarError::NotPresent) => None,
        Err(err) => return Err(err.into()),
    };
    let config_path = config::resolve_config_path(
        env::var("CONFIG_PATH").ok().as_deref(),
        env::var_os("TRIM_PKGVAR").map(PathBuf::from).as_deref(),
    );
    let store = config::ConfigStore::initialize(config_path)?;
    let config_display = store.path().to_path_buf();
    let download_dir = web::effective_download_dir(store.data());
    let now = std::time::SystemTime::now();
    for dir in transfers::cleanup_dirs(&download_dir) {
        let _ = transfers::cleanup_stale_upload_temps(&dir, now);
    }
    let state = Arc::new(web::AppState {
        config: Mutex::new(store),
        auth: Mutex::new(web::AuthRuntime::new()),
        integration: web::IntegrationRuntime::new(),
        transfers: transfers::TransferQueue::new(),
    });
    web::initialize_integration(state.clone()).await;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port(value.as_deref())?)).await?;
    eprintln!(
        "Web listening on {}; config: {}",
        listener.local_addr()?,
        config_display.display()
    );
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let server = axum::serve(listener, web::routes(state)).with_graceful_shutdown(async {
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

#[cfg(test)]
mod tests {
    use super::*;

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
}

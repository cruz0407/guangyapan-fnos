use axum::Router;
use std::{env, io, net::Ipv4Addr, path::PathBuf, sync::Arc};
use tokio::{net::TcpListener, signal};

struct AppState {
    config_path: PathBuf,
}

fn port(value: Option<&str>) -> Result<u16, std::num::ParseIntError> {
    value.unwrap_or("8998").trim().parse()
}

fn config_path(explicit: Option<&str>, pkgvar: Option<PathBuf>) -> PathBuf {
    if let Some(path) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return path.replace('\\', "/").into();
    }
    pkgvar
        .filter(|dir| dir.is_dir())
        .unwrap_or_default()
        .join("config.json")
}

fn routes(state: Arc<AppState>) -> Router {
    // Unimplemented routes retain Axum's 404 until real handlers are mounted.
    Router::<Arc<AppState>>::new().with_state(state)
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
    let state = Arc::new(AppState {
        config_path: config_path(
            env::var("CONFIG_PATH").ok().as_deref(),
            env::var_os("TRIM_PKGVAR").map(PathBuf::from),
        ),
    });
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port(value.as_deref())?)).await?;
    eprintln!(
        "Web listening on {}; config: {}",
        listener.local_addr()?,
        state.config_path.display()
    );
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let server = axum::serve(listener, routes(state)).with_graceful_shutdown(async {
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
        assert_eq!(
            config_path(Some(" custom/config.json "), Some(std::env::temp_dir())),
            PathBuf::from("custom/config.json")
        );
    }

    #[test]
    fn blank_path_uses_pkgvar() {
        let dir = std::env::temp_dir();
        assert_eq!(
            config_path(Some(" "), Some(dir.clone())),
            dir.join("config.json")
        );
    }
}

//! One cloud session and queue for the lifetime of the Web host.
use crate::{
    config::ConfigStore,
    transfers::{
        TransferQueue,
        exec::{DownloadSource, Scheduler},
    },
    web,
};
use guangyapan_hash::cloud::{CloudClient, CloudError};
use guangyapan_hash::local_admin::LogStore;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Construct the one process-wide cloud client. Clones share the same
/// session/token-rotation lock and persistence callback, so Web login/logout
/// and token rotation immediately affect downloads and paired integration.
pub fn create_shared_cloud_client(config: &Arc<Mutex<ConfigStore>>) -> Option<CloudClient> {
    let snapshot = {
        let store = config.lock().unwrap_or_else(|e| e.into_inner());
        Value::Object(store.data().clone())
    };
    let client = CloudClient::from_env(&snapshot).ok()?;
    let config = config.clone();
    Some(client.with_persistence(move |patch| {
        let updates = patch.as_object().ok_or(CloudError::Persistence)?;
        config
            .lock()
            .map_err(|_| CloudError::Persistence)?
            .update(updates.clone())
            .map_err(|_| CloudError::Persistence)
    }))
}

/// In-memory scheduler for short-lived processes (CLI download, unit hosts).
pub fn scheduler(config: Arc<Mutex<ConfigStore>>) -> Scheduler {
    build(config, None, None, None)
}

/// Durable scheduler for the Web host: the queue snapshot (task ids, seq,
/// delivery receipts) survives restarts. Unfinished attempts are recovered as
/// explicit retryable failures and never replayed automatically.
#[allow(dead_code)]
pub fn persistent_scheduler(config: Arc<Mutex<ConfigStore>>) -> Scheduler {
    let path = {
        let store = config.lock().unwrap_or_else(|e| e.into_inner());
        queue_store_path(store.data(), store.path())
    };
    build(config, Some(path), None, None)
}

/// D44 P2: durable scheduler sharing the Web host's `LogStore` so download
/// events land in `/api/logs` and `/api/logs/export`.
#[allow(dead_code)]
pub fn persistent_scheduler_with_logs(
    config: Arc<Mutex<ConfigStore>>,
    logs: LogStore,
) -> Scheduler {
    persistent_scheduler_with_logs_and_cloud(config, logs, None)
}

/// D80 H1: Web host passes the process-wide shared cloud client here so login,
/// logout and token rotation update the scheduler/integration session live.
pub fn persistent_scheduler_with_logs_and_cloud(
    config: Arc<Mutex<ConfigStore>>,
    logs: LogStore,
    cloud: Option<CloudClient>,
) -> Scheduler {
    let path = {
        let store = config.lock().unwrap_or_else(|e| e.into_inner());
        queue_store_path(store.data(), store.path())
    };
    build(config, Some(path), Some(logs), cloud)
}

fn queue_store_path(data: &serde_json::Map<String, Value>, config_path: &Path) -> PathBuf {
    match data
        .get("transfer_queue_file")
        .and_then(Value::as_str)
        .map(str::trim)
    {
        Some(text) if !text.is_empty() => PathBuf::from(text.replace('\\', "/")),
        _ => config_path.with_file_name("transfer_queue.json"),
    }
}

fn build(
    config: Arc<Mutex<ConfigStore>>,
    queue_file: Option<PathBuf>,
    logs: Option<LogStore>,
    cloud: Option<CloudClient>,
) -> Scheduler {
    let slots = {
        let store = config.lock().unwrap_or_else(|e| e.into_inner());
        web::settings_payload(&store)["max_concurrent_downloads"]
            .as_u64()
            .unwrap_or(3) as usize
    };
    let queue = Arc::new(match queue_file {
        Some(path) => TransferQueue::open(path),
        None => TransferQueue::new(),
    });
    let limit_config = config.clone();
    let with_download_limit = |scheduler: Scheduler| {
        let config = limit_config.clone();
        let cap_config = limit_config.clone();
        let connections_config = limit_config.clone();
        let diagnostics_config = limit_config.clone();
        scheduler
            .with_download_limit_provider(move || download_limit_bps(&config))
            .with_download_buffer_cap_provider(move || download_buffer_cap_bps(&cap_config))
            .with_download_connections_provider(move || {
                download_connections_count(&connections_config)
            })
            .with_download_diagnostics_provider(move || {
                download_diagnostics_enabled(&diagnostics_config)
            })
    };
    let with_logs = |scheduler: Scheduler| match &logs {
        Some(logs) => scheduler.with_logs(logs.clone()),
        None => scheduler,
    };
    let client = cloud.or_else(|| create_shared_cloud_client(&config));
    let Some(client) = client else {
        return with_download_limit(with_logs(Scheduler::unavailable(queue, slots)));
    };
    // D80 H1: always install the resolver/listing closures around the shared
    // client, even when the process starts logged out. Web login updates the
    // shared session/credentials in place, so downloads work without restart.
    let web_client = client.clone();
    let list_client = client.clone();
    let mut scheduler = Scheduler::new_with_source(queue, slots, move |id, request_id| {
        let client = web_client.clone();
        async move { resolve_download(&client, &id, request_id.as_deref()).await }
    })
    .with_folder_lister(move |folder_id| {
        let client = list_client.clone();
        async move {
            if !client.has_credentials() && !download_fixture_configured() {
                return Err("云端客户端不可用".to_owned());
            }
            client
                .list_all_files(&folder_id)
                .await
                .map_err(|error| error.to_string())
        }
    });
    scheduler = with_logs(scheduler);
    scheduler.integration_cloud = Some(client);
    with_download_limit(scheduler)
}

/// D48/D49: configured download limit in bytes/second. The Web settings store
/// `download_limit_kbps` in KB/s (0 = unlimited); the queue shares one
/// aggregate limiter across all concurrent tasks. This provider runs on every
/// transferred chunk, so it reads the single field directly instead of
/// building `settings_payload` (whose directory probe dominated real
/// throughput at high limits).
fn download_limit_bps(config: &Arc<Mutex<ConfigStore>>) -> Option<u64> {
    let store = config.lock().unwrap_or_else(|error| error.into_inner());
    let kbps = web::download_limit_kbps(store.data());
    (kbps > 0).then_some(kbps * 1024)
}

/// D50: configured adaptive download batch cap in bytes (`download_buffer_kb`,
/// default 512 KiB, clamped to 64 KiB..=8 MiB by `web::download_buffer_kb`).
/// Like `download_limit_bps` this runs on the chunk/batch boundary hot path,
/// so it reads one config field and never builds the settings payload.
fn download_buffer_cap_bps(config: &Arc<Mutex<ConfigStore>>) -> Option<u64> {
    let store = config.lock().unwrap_or_else(|error| error.into_inner());
    Some(web::download_buffer_kb(store.data()) * 1024)
}

/// D53: configured parallel Range connection count (0 = automatic, 1 = single
/// stream, 2..=16 manual). Read at task start from one config field, without
/// building the settings payload or probing directories.
fn download_connections_count(config: &Arc<Mutex<ConfigStore>>) -> u64 {
    let store = config.lock().unwrap_or_else(|error| error.into_inner());
    web::download_connections(store.data())
}

/// D91: opt-in detailed download diagnostics switch (`download_diagnostics_enabled`,
/// default false). Reads one config field per diagnostic opportunity; used live
/// so toggling applies to running downloads without blocking them.
fn download_diagnostics_enabled(config: &Arc<Mutex<ConfigStore>>) -> bool {
    let store = config.lock().unwrap_or_else(|error| error.into_inner());
    web::download_diagnostics_enabled(store.data())
}

/// Explicit test/isolation fixture detection (mirrors the integration
/// `HTTPS_PROXY` loopback + `SSL_CERT_FILE` pair and the dedicated test-cloud
/// pair). Production logged-out sessions must not issue anonymous cloud calls.
fn download_fixture_configured() -> bool {
    if std::env::var_os("GUANGYAPAN_TEST_CLOUD_PROXY").is_some() {
        return true;
    }
    let proxy_ok = std::env::var("HTTPS_PROXY")
        .ok()
        .and_then(|raw| {
            raw.trim()
                .strip_prefix("http://")?
                .parse::<std::net::SocketAddr>()
                .ok()
        })
        .is_some_and(|addr| addr.ip().is_loopback() && addr.port() != 0);
    proxy_ok && std::env::var_os("SSL_CERT_FILE").is_some_and(|value| !value.is_empty())
}

pub(crate) async fn resolve_download(
    client: &CloudClient,
    id: &str,
    request_id: Option<&str>,
) -> Option<DownloadSource> {
    // D80 H1: no anonymous cloud call when the shared session is logged out,
    // except explicit isolation/test fixtures which use a local fake cloud.
    if !client.has_credentials() && !download_fixture_configured() {
        return None;
    }
    let data = client
        .get_download_url_with_request(id, request_id)
        .await
        .ok()?;
    let url = data["signedURL"].as_str()?;
    let parsed = reqwest::Url::parse(url).ok()?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return None;
    }
    let request_id = data["requestId"]
        .as_str()
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| request_id.map(str::to_owned));
    Some(DownloadSource {
        url: url.to_owned(),
        request_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Map, json};

    fn store_with(values: Value) -> Arc<Mutex<ConfigStore>> {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::initialize(dir.path().join("config.json")).unwrap();
        let config = Arc::new(Mutex::new(store));
        let updates: Map<String, Value> = values.as_object().cloned().unwrap_or_default();
        config.lock().unwrap().update(updates).unwrap();
        config
    }

    #[test]
    fn download_limit_kbps_uses_shared_aggregate_bytes_per_second() {
        let missing = store_with(json!({}));
        assert_eq!(download_limit_bps(&missing), None);
        let zero = store_with(json!({"download_limit_kbps": 0}));
        assert_eq!(download_limit_bps(&zero), None);
        let set = store_with(json!({"download_limit_kbps": 5000}));
        assert_eq!(download_limit_bps(&set), Some(5000 * 1024));
        let text = store_with(json!({"download_limit_kbps": "2048"}));
        assert_eq!(download_limit_bps(&text), Some(2048 * 1024));
        let clamped = store_with(json!({"download_limit_kbps": 99999999}));
        assert_eq!(download_limit_bps(&clamped), Some(1024 * 1024 * 1024));
    }

    #[test]
    fn download_limit_bps_matches_settings_payload_for_edge_values() {
        for value in [
            json!(null),
            json!(-5),
            json!(0),
            json!(""),
            json!("abc"),
            json!(true),
            json!(50_000),
            json!("1024"),
            json!(99999999),
        ] {
            let config = store_with(json!({"download_limit_kbps": value}));
            let store = config.lock().unwrap();
            let payload = web::settings_payload(&store)["download_limit_kbps"]
                .as_u64()
                .unwrap();
            let expected = (payload > 0).then_some(payload * 1024);
            drop(store);
            assert_eq!(
                download_limit_bps(&config),
                expected,
                "download_limit_kbps={payload}"
            );
        }
    }

    #[test]
    fn download_buffer_cap_defaults_to_512_kib_and_clamps_to_range() {
        assert_eq!(
            download_buffer_cap_bps(&store_with(json!({}))),
            Some(512 * 1024)
        );
        // 0 means "default/auto"; negative and non-numeric values fall back.
        for value in [json!(0), json!(-7), json!(""), json!("abc"), json!(null)] {
            let config = store_with(json!({"download_buffer_kb": value}));
            assert_eq!(
                download_buffer_cap_bps(&config),
                Some(512 * 1024),
                "download_buffer_kb={value}"
            );
        }
        for (value, kb) in [
            (json!(1), 64),
            (json!(63), 64),
            (json!(64), 64),
            (json!(512), 512),
            (json!("2048"), 2048),
            (json!(8192), 8192),
            (json!(99999), 8192),
        ] {
            let config = store_with(json!({"download_buffer_kb": value}));
            assert_eq!(
                download_buffer_cap_bps(&config),
                Some(kb * 1024),
                "download_buffer_kb={value}"
            );
        }
    }

    #[test]
    fn d52_scheduler_slots_follow_latest_config_on_startup_and_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, r#"{"max_concurrent_downloads":2}"#).unwrap();
        let store = ConfigStore::initialize(path.clone()).unwrap();
        let config = Arc::new(Mutex::new(store));
        let first = scheduler(config.clone());
        assert_eq!(first.max_concurrent(), 2);
        drop(first);

        // Simulate a saved settings change followed by a queue/host restart.
        {
            let mut store = config.lock().unwrap();
            let mut updates = Map::new();
            updates.insert("max_concurrent_downloads".into(), json!(7));
            store.update(updates).unwrap();
        }
        let restarted = persistent_scheduler(config.clone());
        assert_eq!(restarted.max_concurrent(), 7);
        assert_eq!(
            restarted.max_concurrent(),
            web::settings_payload(&config.lock().unwrap())["max_concurrent_downloads"]
                .as_u64()
                .unwrap() as usize
        );
        drop(restarted);

        // Persisted out-of-range values are clamped by the same settings path.
        {
            let mut store = config.lock().unwrap();
            let mut updates = Map::new();
            updates.insert("max_concurrent_downloads".into(), json!(99));
            store.update(updates).unwrap();
        }
        let clamped = persistent_scheduler(config);
        assert_eq!(clamped.max_concurrent(), 16);
    }

    #[test]
    fn download_limit_bps_reads_are_cheap_enough_for_per_chunk_refresh() {
        // D49: this provider runs for every transferred chunk (and on the
        // limiter's 250 ms refresh tick). Values that only read one config
        // field finish 2000 calls in single-digit milliseconds; the previous
        // `settings_payload` implementation probed `/proc/mounts` and 66
        // `/volN` directories per call and took seconds here.
        let config = store_with(json!({"download_limit_kbps": 50_000}));
        let start = std::time::Instant::now();
        for _ in 0..2000 {
            assert_eq!(download_limit_bps(&config), Some(50_000 * 1024));
        }
        assert!(
            start.elapsed() < std::time::Duration::from_millis(500),
            "download limit provider is too slow for per-chunk refresh: {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn d53_download_connections_defaults_clamps_and_reads_cheaply() {
        assert_eq!(download_connections_count(&store_with(json!({}))), 0);
        for value in [
            json!(0),
            json!(-3),
            json!(""),
            json!("abc"),
            json!(null),
            json!(true),
        ] {
            let config = store_with(json!({"download_connections": value}));
            assert_eq!(
                download_connections_count(&config),
                0,
                "download_connections={value}"
            );
        }
        for (value, expected) in [
            (json!(1), 1),
            (json!("2"), 2),
            (json!(4), 4),
            (json!(16), 16),
            (json!(17), 16),
            (json!(99999), 16),
        ] {
            let config = store_with(json!({"download_connections": value}));
            assert_eq!(
                download_connections_count(&config),
                expected,
                "download_connections={value}"
            );
        }
        let config = store_with(json!({"download_connections": 4}));
        let start = std::time::Instant::now();
        for _ in 0..2000 {
            assert_eq!(download_connections_count(&config), 4);
        }
        assert!(
            start.elapsed() < std::time::Duration::from_millis(500),
            "download connections provider is too slow: {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn d91_download_diagnostics_provider_defaults_off_and_reads_cheaply() {
        assert!(!download_diagnostics_enabled(&store_with(json!({}))));
        for value in [
            json!(false),
            json!(0),
            json!(""),
            json!("false"),
            json!("bad"),
            json!(null),
            json!([]),
        ] {
            let config = store_with(json!({"download_diagnostics_enabled": value}));
            assert!(
                !download_diagnostics_enabled(&config),
                "download_diagnostics_enabled={value}"
            );
        }
        for value in [
            json!(true),
            json!(1),
            json!("true"),
            json!("1"),
            json!("on"),
        ] {
            let config = store_with(json!({"download_diagnostics_enabled": value}));
            assert!(
                download_diagnostics_enabled(&config),
                "download_diagnostics_enabled={value}"
            );
        }
        let config = store_with(json!({"download_diagnostics_enabled": true}));
        let start = std::time::Instant::now();
        for _ in 0..2000 {
            assert!(download_diagnostics_enabled(&config));
        }
        assert!(
            start.elapsed() < std::time::Duration::from_millis(500),
            "download diagnostics provider is too slow: {:?}",
            start.elapsed()
        );
    }
}

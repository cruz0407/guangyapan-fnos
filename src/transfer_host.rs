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

/// In-memory scheduler for short-lived processes (CLI download, unit hosts).
pub fn scheduler(config: Arc<Mutex<ConfigStore>>) -> Scheduler {
    build(config, None, None)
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
    build(config, Some(path), None)
}

/// D44 P2: durable scheduler sharing the Web host's `LogStore` so download
/// events land in `/api/logs` and `/api/logs/export`.
pub fn persistent_scheduler_with_logs(
    config: Arc<Mutex<ConfigStore>>,
    logs: LogStore,
) -> Scheduler {
    let path = {
        let store = config.lock().unwrap_or_else(|e| e.into_inner());
        queue_store_path(store.data(), store.path())
    };
    build(config, Some(path), Some(logs))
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
) -> Scheduler {
    let (snapshot, slots) = {
        let store = config.lock().unwrap_or_else(|e| e.into_inner());
        let slots = web::settings_payload(&store)["max_concurrent_downloads"]
            .as_u64()
            .unwrap_or(3) as usize;
        (Value::Object(store.data().clone()), slots)
    };
    let queue = Arc::new(match queue_file {
        Some(path) => TransferQueue::open(path),
        None => TransferQueue::new(),
    });
    let has_account = ["access_token", "refresh_token"].iter().any(|&key| {
        snapshot[key]
            .as_str()
            .is_some_and(|value| !value.trim().is_empty())
    });
    let integration_enabled = snapshot["integration"]["enabled"] == true;
    let limit_config = config.clone();
    let with_download_limit = |scheduler: Scheduler| {
        let config = limit_config.clone();
        let cap_config = limit_config.clone();
        let connections_config = limit_config.clone();
        scheduler
            .with_download_limit_provider(move || download_limit_bps(&config))
            .with_download_buffer_cap_provider(move || download_buffer_cap_bps(&cap_config))
            .with_download_connections_provider(move || {
                download_connections_count(&connections_config)
            })
    };
    let with_logs = |scheduler: Scheduler| match &logs {
        Some(logs) => scheduler.with_logs(logs.clone()),
        None => scheduler,
    };
    if !has_account && !integration_enabled {
        return with_download_limit(with_logs(Scheduler::unavailable(queue, slots)));
    }
    let Ok(client) = CloudClient::from_env(&snapshot) else {
        return with_download_limit(with_logs(Scheduler::unavailable(queue, slots)));
    };
    // Merge only the rotation patch into current settings, never the startup snapshot.
    let client = client.with_persistence(move |patch| {
        let updates = patch.as_object().ok_or(CloudError::Persistence)?;
        config
            .lock()
            .map_err(|_| CloudError::Persistence)?
            .update(updates.clone())
            .map_err(|_| CloudError::Persistence)
    });
    // Integration shares this account client (same session/token rotation and
    // config persistence as cloud-add/downloads). Keep it installed even when
    // integration is currently disabled so a live enable switch can use it.
    let mut scheduler = if has_account {
        let web_client = client.clone();
        let list_client = client.clone();
        Scheduler::new_with_source(queue, slots, move |id, request_id| {
            let client = web_client.clone();
            async move { resolve_download(&client, &id, request_id.as_deref()).await }
        })
        .with_folder_lister(move |folder_id| {
            let client = list_client.clone();
            async move {
                client
                    .list_all_files(&folder_id)
                    .await
                    .map_err(|error| error.to_string())
            }
        })
    } else {
        with_logs(Scheduler::unavailable(queue, slots))
    };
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

pub(crate) async fn resolve_download(
    client: &CloudClient,
    id: &str,
    request_id: Option<&str>,
) -> Option<DownloadSource> {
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
}

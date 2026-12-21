//! One cloud session and queue for the lifetime of the Web host.
use crate::{
    config::ConfigStore,
    transfers::{TransferQueue, exec::Scheduler},
    web,
};
use guangyapan_hash::cloud::{CloudClient, CloudError};
use serde_json::Value;
use std::sync::{Arc, Mutex};

pub fn scheduler(config: Arc<Mutex<ConfigStore>>) -> Scheduler {
    let (snapshot, slots) = {
        let store = config.lock().unwrap_or_else(|e| e.into_inner());
        let slots = web::settings_payload(&store)["max_concurrent_downloads"]
            .as_u64()
            .unwrap_or(3) as usize;
        (Value::Object(store.data().clone()), slots)
    };
    let queue = Arc::new(TransferQueue::new());
    let has_account = ["access_token", "refresh_token"].iter().any(|&key| {
        snapshot[key]
            .as_str()
            .is_some_and(|value| !value.trim().is_empty())
    });
    let integration_enabled = snapshot["integration"]["enabled"] == true;
    if !has_account && !integration_enabled {
        return Scheduler::unavailable(queue, slots);
    }
    let Ok(client) = CloudClient::from_env(&snapshot) else {
        return Scheduler::unavailable(queue, slots);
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
    // Integration may use the same anonymous proxy session as cloud submission.
    // This never grants unauthenticated Web queue entries a resolver.
    let mut scheduler = if has_account {
        let web_client = client.clone();
        Scheduler::new(queue, slots, move |id| {
            let client = web_client.clone();
            async move { resolve(&client, &id).await }
        })
    } else {
        Scheduler::unavailable(queue, slots)
    };
    if integration_enabled {
        scheduler.integration_cloud = Some(client);
    }
    scheduler
}

pub(crate) async fn resolve(client: &CloudClient, id: &str) -> Option<String> {
    let data = client.get_download_url(id).await.ok()?;
    let url = data["signedURL"].as_str()?;
    let parsed = reqwest::Url::parse(url).ok()?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return None;
    }
    Some(url.to_owned())
}

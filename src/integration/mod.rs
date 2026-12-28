//! Keep one `Mutex<Option<JobStore>>` per AppState. Run store operations on blocking
//! workers. Cloud calls use detached snapshots and never hold the store mutex.
//!
//! Wiring: initialize once via `JobStore::open(store.path(),
//! store.data().get("integration").unwrap_or(&Value::Null))`. Keep an open error
//! distinct from disabled (`None`); do not replace damaged data with an empty store.
//! After integration-token auth, GET /api/integration/jobs/{id} wraps Some in
//! `{"job": ...}`, maps None to not_found and propagates I/O errors without paths.
//! No separate worker may write the same jobs file. The host owns timer shutdown.
//!
//! Production paired jobs use the signed-in Guangyapan account cloud client
//! (same official `cloudcollection` endpoints, token rotation/persistence and
//! TLS checks as normal Web cloud-add); explicit loopback TLS proxies remain
//! only for isolation fixtures. Only new or explicitly retried jobs own local
//! queue attempts.

use serde_json::{Value, json};
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

mod cloud;
mod commands;
mod pairing;
pub use commands::{Action, execute, refresh_for_client, refresh_live, revoke_client_jobs};
pub use pairing::{AuthClient, PairFailure, PairManager};
#[cfg(test)]
mod tests;
mod verify;

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

fn text<'a>(v: &'a Value, key: &str) -> io::Result<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid("missing job field"))
}

pub struct JobStore {
    path: PathBuf,
    data: Value,
    snapshot: Option<Vec<u8>>,
    roots: Vec<PathBuf>,
    legacy_roots: Vec<PathBuf>,
    stability_seconds: f64,
    max_attempts: u64,
    pub(crate) transfers: Option<crate::transfers::exec::Scheduler>,
    live: HashSet<String>,
    // Ephemeral only: never share scan state between stores or paired clients.
    polls: commands::PollDomains,
    /// D80 M2 / D81 F2: revoked paired-client ids. Jobs owned by these clients
    /// are refused by reconcile/refresh/drive even before the next restart.
    revoked_clients: HashSet<String>,
}

impl JobStore {
    /// `integration` is the integration subobject, not the entire config.
    /// `approved_roots` are the paired clients' administrator-approved
    /// directories (one per client); manual `allowed_roots` no longer exists.
    /// Disabled => None. Invalid stores are never truncated or treated as empty.
    #[allow(dead_code)] // test/convenience wrapper; production uses open_with_revoked_clients
    pub fn open(
        config_path: &Path,
        integration: &Value,
        approved_roots: &[PathBuf],
    ) -> io::Result<Option<Self>> {
        Self::open_with_revoked_clients(config_path, integration, approved_roots, &HashSet::new())
    }

    /// D84-2: open the store with the revoked-client set already installed so
    /// startup reconcile skips historical revoked jobs before their removed
    /// directories are validated against `roots`.
    #[allow(dead_code)]
    pub fn open_with_revoked_clients(
        config_path: &Path,
        integration: &Value,
        approved_roots: &[PathBuf],
        revoked_clients: &HashSet<String>,
    ) -> io::Result<Option<Self>> {
        Self::open_with_queue(
            config_path,
            integration,
            approved_roots,
            revoked_clients,
            None,
        )
    }

    pub(crate) fn open_with_queue(
        config_path: &Path,
        integration: &Value,
        approved_roots: &[PathBuf],
        revoked_clients: &HashSet<String>,
        transfers: Option<crate::transfers::exec::Scheduler>,
    ) -> io::Result<Option<Self>> {
        if integration["enabled"] != true {
            return Ok(None);
        }
        let path = match integration["jobs_file"].as_str().map(str::trim) {
            Some(s) if !s.is_empty() => PathBuf::from(s),
            _ => config_path.with_file_name("integration_jobs.json"),
        };
        let stability_seconds = match &integration["stability_seconds"] {
            Value::String(s) => s.parse().ok(),
            v => v.as_f64(),
        }
        .filter(|v| v.is_finite())
        .unwrap_or(15.0)
        .max(0.0);
        let snapshot = read_snapshot(&path)?;
        let data: Value = match &snapshot {
            Some(bytes) => serde_json::from_slice(bytes)?,
            None => json!({"version":1,"jobs":[]}),
        };
        if data["version"] != 1 {
            return Err(invalid("unsupported jobs version"));
        }
        let jobs = data["jobs"]
            .as_array()
            .ok_or_else(|| invalid("invalid jobs list"))?;
        let mut ids = HashSet::new();
        let mut legacy_roots: Vec<PathBuf> = Vec::new();
        for job in jobs {
            if !ids.insert(text(job, "job_id")?) {
                return Err(invalid("duplicate job id"));
            }
            text(job, "status")?;
            // Legacy manual-token jobs have no client_id; keep them able to
            // finish after migration without exposing any new auth path.
            if job
                .get("client_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .is_empty()
                && let Some(raw) = job["base_dir"]
                    .as_str()
                    .or_else(|| job["target_dir"].as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                let normalized = raw.replace('\\', "/");
                let candidate = PathBuf::from(&normalized);
                if candidate.is_absolute()
                    && !normalized.split('/').any(|s| s == "..")
                    && !candidate
                        .components()
                        .any(|c| c.as_os_str().eq_ignore_ascii_case(".guangyapan-incomplete"))
                    && !legacy_roots.iter().any(|existing| existing == &candidate)
                {
                    legacy_roots.push(candidate);
                }
            }
        }
        let mut roots: Vec<PathBuf> = approved_roots.to_vec();
        for legacy in &legacy_roots {
            if !roots.iter().any(|root| root == legacy) {
                roots.push(legacy.clone());
            }
        }
        let mut store = Self {
            path,
            data,
            snapshot,
            transfers,
            live: HashSet::new(),
            polls: Default::default(),
            revoked_clients: revoked_clients.clone(),
            roots,
            legacy_roots,
            stability_seconds,
            max_attempts: integration["max_attempts"]
                .as_u64()
                .or_else(|| integration["max_attempts"].as_str()?.parse().ok())
                .unwrap_or(3)
                .max(1),
        };
        // Reattach only fully assigned managed jobs; never replay interrupted cloud
        // submissions or create work merely by opening an old store.
        if let Some(queue) = &store.transfers {
            for job in store.data["jobs"]
                .as_array()
                .ok_or_else(|| invalid("invalid jobs list"))?
            {
                if !matches!(job["status"].as_str(), Some("downloading" | "cloud_done"))
                    || store.client_revoked(job)
                {
                    continue;
                }
                if let Some(files) = job["files"].as_array()
                    && !files.is_empty()
                    && files.iter().all(|file| {
                        let status = file["transfer_task_id"]
                            .as_str()
                            .and_then(|id| queue.managed_status(id));
                        matches!(status.as_deref(), Some("paused" | "completed" | "deleted"))
                    })
                {
                    store.live.insert(text(job, "job_id")?.to_owned());
                }
            }
        }
        store.reconcile_all()?;
        Ok(Some(store))
    }

    pub(crate) fn active_jobs(&self) -> Vec<String> {
        self.live.iter().cloned().collect()
    }

    pub fn reconcile_all(&mut self) -> io::Result<()> {
        self.reconcile(None)
    }

    pub fn owns(&self, id: &str, client_id: &str) -> bool {
        self.data["jobs"]
            .as_array()
            .map(|jobs| {
                jobs.iter()
                    .any(|job| job["job_id"] == id && job["client_id"] == client_id)
            })
            .unwrap_or(false)
    }

    pub fn update_client_roots(&mut self, approved_roots: &[PathBuf]) {
        let mut roots = approved_roots.to_vec();
        for legacy in &self.legacy_roots {
            if !roots.iter().any(|root| root == legacy) {
                roots.push(legacy.clone());
            }
        }
        self.roots = roots;
    }

    #[allow(dead_code)] // retained for callers/tests that open first and set later
    pub fn set_revoked_clients(&mut self, ids: HashSet<String>) {
        self.revoked_clients = ids;
    }

    pub(crate) fn client_revoked(&self, job: &Value) -> bool {
        job["client_id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .is_some_and(|id| self.revoked_clients.contains(id))
    }

    pub fn enforce_revoked_clients(&mut self) -> io::Result<()> {
        let mut next = self.data.clone();
        let now = json!(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_secs()
        );
        let mut changed = false;
        let mut cancelled_ids = Vec::new();
        for job in next["jobs"]
            .as_array_mut()
            .ok_or_else(|| invalid("invalid jobs list"))?
        {
            if !self.client_revoked(job) {
                continue;
            }
            let id = text(job, "job_id")?.to_owned();
            cancelled_ids.push(id);
            if matches!(job["status"].as_str(), Some("local_done" | "cancelled")) {
                continue;
            }
            job["status"] = json!("cancelled");
            job["last_error"] = json!("客户端授权已吊销");
            job["can_retry"] = json!(false);
            job["updated_at"] = now.clone();
            changed = true;
        }
        for id in cancelled_ids {
            self.live.remove(&id);
        }
        if changed {
            next["updated_at"] = now;
            self.commit(next)?;
        }
        Ok(())
    }

    pub fn get_job(&mut self, id: &str) -> io::Result<Option<Value>> {
        self.reconcile(Some(id))?;
        Ok(self.data["jobs"]
            .as_array()
            .ok_or_else(|| invalid("invalid jobs list"))?
            .iter()
            .find(|job| job["job_id"] == id)
            .map(public_job))
    }

    pub fn get_job_for_client(&mut self, id: &str, client_id: &str) -> io::Result<Option<Value>> {
        if !self.owns(id, client_id) {
            return Ok(None);
        }
        self.get_job(id)
    }

    // Commit the entire snapshot before exposing a transition, including its timestamp.
    fn reconcile(&mut self, id: Option<&str>) -> io::Result<()> {
        let mut next = self.data.clone();
        let now = SystemTime::now();
        let timestamp = json!(
            now.duration_since(UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_secs()
        );
        for job in next["jobs"]
            .as_array_mut()
            .ok_or_else(|| invalid("invalid jobs list"))?
        {
            // A consumer may have moved a delivered file. Never redeliver it or
            // let its absence prevent other jobs from recovering on startup.
            // Live attempts must check their queue outcome before disk verification.
            if (self.transfers.is_some() && self.live.contains(text(job, "job_id")?))
                || (id.is_none() && job["status"] == "local_done")
                || id.is_some_and(|id| job["job_id"] != id)
                || self.client_revoked(job)
            {
                continue;
            }
            let before = job.clone();
            verify::reconcile(job, &self.roots, self.stability_seconds, now)?;
            if *job != before {
                job["updated_at"] = timestamp.clone();
                if job["status"] == "local_done" {
                    job["completed_at"] = timestamp.clone();
                }
            }
        }
        if next != self.data {
            next["updated_at"] = timestamp;
            self.commit(next)?;
        }
        Ok(())
    }

    fn commit(&mut self, next: Value) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(&next)?;
        atomic_save(&self.path, &bytes, self.snapshot.as_deref())?;
        self.snapshot = Some(bytes);
        self.data = next;
        Ok(())
    }
}

fn read_snapshot(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => fs::read(path).map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
        _ => Err(invalid("not a regular jobs file")),
    }
}

fn atomic_save(path: &Path, bytes: &[u8], previous: Option<&[u8]>) -> io::Result<()> {
    let nonce = getrandom::u64().map_err(|_| io::Error::other("temporary name unavailable"))?;
    let temp = path.with_file_name(format!(".integration_jobs.{nonce:016x}.tmp"));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        // Detect out-of-band edits. AppState remains the sole writer, not a cross-process lock.
        if read_snapshot(path)?.as_deref() != previous {
            return Err(invalid("jobs file changed externally; reload required"));
        }
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

// Allowlist rather than returning the persisted job (magnet, hashes, future fields).
fn public_job(job: &Value) -> Value {
    let mut result = json!({});
    for key in [
        "job_id",
        "idempotency_key",
        "name",
        "status",
        "cloud_task_id",
        "target_dir",
        "landing_dir",
        "wrap_folder_name",
        "last_error",
        "quarantine_dir",
    ] {
        result[key] = json!(job[key].as_str().unwrap_or_default());
    }
    // A pending scan is not a terminal error. Also present older persisted
    // notices under the non-terminal key until the next successful refresh.
    if job["status"] == "cloud_pending" {
        let legacy_notice = job["last_error"]
            .as_str()
            .filter(|s| s.starts_with("云任务查询："));
        if legacy_notice.is_some() {
            result["last_error"] = json!("");
        }
        if let Some(notice) = job["poll_notice"]
            .as_str()
            .or(legacy_notice)
            .filter(|s| s.starts_with("云任务查询："))
        {
            result["poll_notice"] = json!(notice);
        }
    }
    for key in ["attempts", "created_at", "updated_at"] {
        result[key] = job[key].as_number().map_or(json!(0), |n| json!(n));
    }
    result["can_retry"] = json!(job["can_retry"] == true);
    let mut verified = 0;
    let mut files = vec![];
    for f in job["files"].as_array().into_iter().flatten() {
        let valid = f["state"] == "verified"
            && matches!(job["status"].as_str(), Some("downloading" | "local_done"))
            && job["cloud_done"] == true
            && job["auto_download"] != false;
        if valid {
            verified += 1;
        }
        let state = if !valid && f["state"] == "verified" {
            "pending"
        } else {
            f["state"].as_str().unwrap_or("pending")
        };
        files.push(json!({"file_id":f["file_id"].as_str().unwrap_or_default(),"file_name":f["file_name"].as_str().unwrap_or_default(),
            "size":f["size"].as_u64().unwrap_or_default(),"state":state,
            "path":if valid { f["path"].as_str() } else { None },
            "verified_size":if valid { f["verified_size"].as_u64().unwrap_or_default() } else {0}}));
    }
    let total = files.len();
    let percent = if total == 0 {
        0
    } else if verified == total {
        100
    } else {
        ((100.0 * verified as f64 / total as f64).round_ties_even() as usize).min(99)
    };
    result["progress"] = json!({"completed_files":verified,"verified_files":verified,"total_files":total,"percent":percent});
    result["files"] = Value::Array(files);
    result
}

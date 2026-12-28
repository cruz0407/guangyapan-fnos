//! Share list pages inside one account store and one client permission domain.
//! Concurrent GETs serve the last committed snapshot; they never queue another
//! scan behind a slow page. Nothing here is a submission or a retry of one.
use super::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(in crate::integration) type PollDomains = HashMap<String, Arc<Mutex<Window>>>;
#[derive(Default)]
pub(in crate::integration) struct Window {
    next: Option<Instant>,
    failures: u32,
    generations: HashMap<String, (String, Value)>,
}

fn pending(job: &Value, task: &str, attempts: &Value) -> bool {
    job["status"] == "cloud_pending"
        && job["cloud_done"] != true
        && job["cloud_task_id"] == task
        && job["attempts"] == *attempts
}

fn owner(job: &Value) -> &str {
    job["client_id"].as_str().unwrap_or_default()
}

pub(super) fn poll_pending(
    shared: &Shared,
    id: &str,
    task_id: &str,
    attempts: &Value,
    cloud: &impl Cloud,
) -> Result<()> {
    scan_pending(shared, id, task_id, attempts, cloud, false)
}

pub(super) fn poll_submitted(
    shared: &Shared,
    id: &str,
    task_id: &str,
    attempts: &Value,
    cloud: &impl Cloud,
) -> Result<()> {
    scan_pending(shared, id, task_id, attempts, cloud, true)
}

fn scan_pending(
    shared: &Shared,
    id: &str,
    task_id: &str,
    attempts: &Value,
    cloud: &impl Cloud,
    after_submit: bool,
) -> Result<()> {
    let Some((domain, gate)) = locked(shared, |s| {
        let job = s.find(id)?;
        if !pending(&job, task_id, attempts) || s.client_revoked(&job) {
            return Ok(None);
        }
        let domain = owner(&job).to_owned();
        let gate = s.polls.entry(domain.clone()).or_default().clone();
        Ok(Some((domain, gate)))
    })?
    else {
        return Ok(());
    };
    let Ok(mut window) = gate.try_lock() else {
        return Ok(());
    };
    if window.next.is_some_and(|t| t > Instant::now())
        && window
            .generations
            .get(id)
            .is_some_and(|(task, generation)| task == task_id && generation == attempts)
    {
        return Ok(());
    }
    let authorized = |s: &JobStore| {
        s.polls.get(&domain).is_some_and(|g| Arc::ptr_eq(g, &gate))
            && !s.revoked_clients.contains(&domain)
    };
    let jobs: HashMap<String, (String, Value)> = locked(shared, |s| {
        if !authorized(s) {
            return Ok(HashMap::new());
        }
        Ok(s.jobs()
            .iter()
            .filter_map(|j| {
                let key = j["job_id"].as_str()?;
                let task = j["cloud_task_id"].as_str().filter(|v| !v.is_empty())?;
                if owner(j) != domain
                    || !(key == id || s.live.contains(key))
                    || !pending(j, task, &j["attempts"])
                {
                    return None;
                }
                Some((key.to_owned(), (task.to_owned(), j["attempts"].clone())))
            })
            .collect())
    })?;
    if !jobs
        .get(id)
        .is_some_and(|(task, generation)| task == task_id && generation == attempts)
    {
        return Ok(());
    }
    let wanted: HashSet<_> = jobs.values().map(|(task, _)| task.as_str()).collect();
    let (found, end) = cloud::scan(cloud, &wanted, || {
        locked(shared, |s| {
            Ok(authorized(s)
                && s.jobs().iter().any(|j| {
                    owner(j) == domain
                        && j["job_id"]
                            .as_str()
                            .and_then(|key| jobs.get(key))
                            .is_some_and(|(task, attempts)| pending(j, task, attempts))
                }))
        })
        .unwrap_or(false)
    });
    if end == cloud::ScanEnd::Stopped {
        return Ok(());
    }
    let mut expansions = HashMap::new();
    for (key, (task, generation)) in &jobs {
        let Some(item) = found.get(task) else {
            continue;
        };
        if (item["resType"] == 2 || item["resType"] == "2")
            && locked(shared, |s| {
                Ok(authorized(s) && pending(&s.find(key)?, task, generation))
            })?
            && let Some(files) = delivery::expand(shared, key, item)?
        {
            expansions.insert(key.clone(), files);
        }
    }
    // Revalidate client, task, cancellation and generation after all cloud I/O.
    // Commit changed jobs together rather than rewriting the store per match.
    locked(shared, |s| {
        if !authorized(s) {
            return Ok(());
        }
        let mut data = s.data.clone();
        let stamp = now();
        let mut changed = false;
        for job in data["jobs"].as_array_mut().ok_or_else(invalid)? {
            let key = job["job_id"].as_str().unwrap_or_default().to_owned();
            let Some((task, generation)) = jobs.get(&key) else {
                continue;
            };
            if owner(job) != domain || !pending(job, task, generation) || s.client_revoked(job) {
                continue;
            }
            let before = job.clone();
            // Earlier snapshots placed transient notices in the terminal field.
            if job["last_error"]
                .as_str()
                .is_some_and(|v| v.starts_with("云任务查询："))
            {
                job["last_error"] = json!("");
            }
            if let Some(item) = found.get(task) {
                job.as_object_mut()
                    .ok_or_else(invalid)?
                    .remove("poll_notice");
                cloud::apply_task(job, item);
                if job["status"] == "cloud_pending"
                    && let Some(files) = expansions.remove(&key)
                {
                    job["delivered_files"] = Value::Array(files);
                    job["cloud_done"] = json!(true);
                    job["status"] = json!("cloud_done");
                }
            } else {
                let age = stamp.as_f64().unwrap_or_default()
                    - job["created_at"].as_f64().unwrap_or_default();
                job["poll_notice"] = json!(match end {
                    cloud::ScanEnd::Upstream => "云任务查询：上游暂时不可用，稍后重查",
                    cloud::ScanEnd::Window => "云任务查询：前 2000 项内未找到任务，请检查云端记录",
                    _ if age >= 86400.0 => "云任务查询：超过一天未找到任务，请检查云端记录",
                    _ => "云任务查询：暂未找到任务，稍后重查",
                });
            }
            if *job != before {
                job["updated_at"] = stamp.clone();
                changed = true;
            }
        }
        if changed {
            data["updated_at"] = stamp;
            s.commit(data)?;
        }
        Ok(())
    })?;
    window.failures = if found.len() < wanted.len() {
        (window.failures + 1).min(6)
    } else {
        0
    };
    let delay = Duration::from_millis((1000 << window.failures) + random().unwrap_or(0) % 500);
    window.next = Some(Instant::now() + delay);
    let allow_refresh =
        after_submit && end == cloud::ScanEnd::Upstream && !found.contains_key(task_id);
    window.generations = jobs;
    // The first GET after a disconnected create/retry must be able to recover
    // immediately. Exempt only this generation; the GET itself still joins a
    // concurrent leader and its result consumes the usual backoff window.
    if allow_refresh {
        window.generations.remove(id);
    }
    Ok(())
}

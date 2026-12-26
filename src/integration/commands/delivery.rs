//! Bridge only jobs created or retried by this process. The store serializes
//! reservations, but never holds its lock during a cloud request.
use super::*;

pub(super) fn expand(shared: &Shared, id: &str, task: &Value) -> Result<Option<Vec<Value>>> {
    if !(task["resType"] == 2 || task["resType"] == "2")
        || !(task["status"] == 2 || task["status"] == "2")
    {
        return Ok(None);
    }
    let Some(folder) = task["fileId"].as_str().filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let (client, job) = locked(shared, |s| {
        Ok((
            s.transfers
                .as_ref()
                .and_then(|q| q.integration_cloud.clone()),
            s.find(id)?,
        ))
    })?;
    let Some(client) = client else {
        return Ok(None);
    };
    let mut entries = Vec::new();
    for page in 0..100 {
        let Ok(data) =
            tokio::runtime::Handle::current().block_on(client.list_files(folder, page, 100, 3, 1))
        else {
            return Ok(None);
        };
        let Some(list) = data["list"].as_array() else {
            return Ok(None);
        };
        entries.extend(list.iter().cloned());
        if data["total"]
            .as_u64()
            .map_or(list.len() < 100, |total| entries.len() as u64 >= total)
        {
            return Ok(select(&job, &entries));
        }
        if list.is_empty() {
            break;
        }
    }
    Ok(None)
}

fn select(job: &Value, entries: &[Value]) -> Option<Vec<Value>> {
    let expected = job["expected_files"].as_array()?;
    if expected.is_empty()
        && ["file_names", "file_indexes"].iter().any(|&k| {
            job["selection"][k]
                .as_array()
                .is_some_and(|a| !a.is_empty())
        })
    {
        return None;
    }
    let mut names = std::collections::HashSet::new();
    let mut ids = std::collections::HashSet::new();
    let mut files = Vec::new();
    for item in entries {
        if item["resType"] != 1 && item["resType"] != "1" {
            continue;
        }
        let name = item["fileName"].as_str()?;
        let matched = expected.iter().find(|f| f["file_name"] == name);
        if !expected.is_empty() && matched.is_none() {
            continue;
        }
        verify::leaf(name).ok()?;
        let fid = item["fileId"].as_str().filter(|id| !id.is_empty())?;
        if !names.insert(name.to_lowercase()) || !ids.insert(fid) {
            return None;
        }
        let size = item["fileSize"]
            .as_u64()
            .filter(|n| *n > 0)
            .or_else(|| matched?["size"].as_u64())
            .unwrap_or_default();
        files.push(json!({"file_id":fid,"file_name":name,"size":size,"res_type":1}));
    }
    if files.is_empty()
        || !expected.iter().all(|e| {
            files
                .iter()
                .filter(|f| f["file_name"] == e["file_name"])
                .count()
                == 1
        })
    {
        return None;
    }
    Some(files)
}

pub(super) fn stop(store: &JobStore, job: &Value) {
    if !store
        .live
        .contains(job["job_id"].as_str().unwrap_or_default())
    {
        return;
    }
    if let Some(queue) = &store.transfers {
        for file in job["files"].as_array().into_iter().flatten() {
            if let Some(id) = file["transfer_task_id"].as_str()
                && queue.managed_status(id).is_some()
            {
                queue.cancel(id);
            }
        }
    }
}

pub(super) fn drive(store: &mut JobStore, id: &str) -> Result<()> {
    if !store.live.contains(id) {
        return Ok(());
    }
    let Some(queue) = store.transfers.clone() else {
        return Ok(());
    };
    let mut job = store.find(id)?;
    if store.client_revoked(&job) {
        store.live.remove(id);
        return Ok(());
    }
    match job["status"].as_str() {
        Some("cloud_done" | "downloading") => (),
        Some("cloud_pending") => return Ok(()),
        _ => {
            store.live.remove(id);
            return Ok(());
        }
    }
    // A failed/cancelled worker cannot be converted into success by an
    // unrelated file appearing at the destination. Wait for publication first.
    let mut running = false;
    for task in job["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| f["transfer_task_id"].as_str())
        .filter(|s| !s.is_empty())
    {
        match queue.managed_status(task).as_deref() {
            Some("completed") => (),
            Some("pending" | "getting_url" | "downloading" | "paused") => running = true,
            Some("deleted") => {
                // Explicit unlink is not a worker failure. Keep sibling deliveries in place.
                stop(store, &job);
                job["status"] = json!("cancelled");
                job["last_error"] = json!("用户已删除下载文件");
                job["can_retry"] = json!(false);
                store.save(job)?;
                store.live.remove(id);
                return Ok(());
            }
            _ => {
                finish(store, job, true)?;
                return Ok(());
            }
        }
    }
    if running {
        return Ok(());
    }
    let before = job.clone();
    verify::reconcile(
        &mut job,
        &store.roots,
        store.stability_seconds,
        SystemTime::now(),
    )?;
    if job["status"] == "local_done" {
        job["completed_at"] = now();
        store.save(job)?;
        store.live.remove(id);
        return Ok(());
    }
    let dir = verify::landing(&job, &store.roots)?.to_owned();
    if !dir.try_exists()? {
        fs::create_dir(&dir)?;
    }
    verify::landing(&job, &store.roots)?;
    let mut failed = false;
    for file in job["files"].as_array_mut().ok_or_else(invalid)? {
        if file["state"] == "verified" {
            continue;
        }
        if file["transfer_task_id"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
        {
            // A complete publication still inside the stability window is not a retry.
            continue;
        }
        let name = text(file, "safe_name")?;
        let size =
            i64::try_from(file["size"].as_u64().ok_or_else(invalid)?).map_err(|_| invalid())?;
        let Some(task) = queue.enqueue_managed(text(file, "file_id")?, name, &slash(&dir), size)
        else {
            failed = true;
            break;
        };
        file["transfer_task_id"] = json!(task);
        file["state"] = json!("downloading");
    }
    if failed {
        finish(store, job, true)?;
    } else if before != job
        && let Err(err) = store.save(job.clone())
    {
        stop(store, &job);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_selection_fails_closed_on_missing_ambiguous_or_unsafe_entries() {
        let mut job =
            json!({"expected_files":[{"file_name":"b","size":7}],"selection":{"file_indexes":[1]}});
        let a = json!({"resType":1,"fileId":"fa","fileName":"a"});
        let b = json!({"resType":1,"fileId":"fb","fileName":"b"});
        let selected = select(&job, &[a.clone(), b.clone()]).unwrap();
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0]["size"], 7);
        assert!(select(&job, std::slice::from_ref(&a)).is_none());
        assert!(select(&job, &[b.clone(), b]).is_none());
        job["expected_files"] = json!([]);
        assert!(select(&job, &[a]).is_none());
        job["selection"] = json!({});
        assert!(select(&job, &[json!({"resType":1,"fileId":"x","fileName":"../x"})]).is_none());
    }
}

use super::{invalid, text};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

pub(super) fn leaf(name: &str) -> io::Result<()> {
    if name.is_empty()
        || name.starts_with(' ')
        || name.ends_with(['.', ' '])
        || name.contains(['/', '\\', ':', '\0'])
        || name.chars().any(char::is_control)
        || name.eq_ignore_ascii_case(".guangyapan-incomplete")
        || [".tmp", ".part", ".aria2", ".crdownload"]
            .iter()
            .any(|ext| name.to_ascii_lowercase().ends_with(ext))
    {
        return Err(invalid("unsafe job or file name"));
    }
    Ok(())
}

/// D86: validated single-component wrap folder name used for local landing.
pub(super) fn wrap_leaf(name: &str) -> io::Result<()> {
    if name.is_empty()
        || name.starts_with(' ')
        || name.ends_with(['.', ' '])
        || name.contains(['/', '\\', ':', '\0'])
        || name.chars().any(char::is_control)
        || name == "."
        || name == ".."
        || name.eq_ignore_ascii_case(".guangyapan-incomplete")
    {
        return Err(invalid("unsafe wrap folder name"));
    }
    Ok(())
}

fn directory(raw: &str) -> io::Result<&Path> {
    let path = Path::new(raw);
    if (cfg!(unix) && raw.contains('\\'))
        || !path.is_absolute()
        || path.components().any(|c| {
            c == Component::ParentDir
                || c.as_os_str().eq_ignore_ascii_case(".guangyapan-incomplete")
        })
    {
        return Err(invalid("invalid landing path"));
    }
    Ok(path)
}

pub(super) fn landing<'a>(job: &'a Value, roots: &[PathBuf]) -> io::Result<&'a Path> {
    let target = directory(text(job, "target_dir")?)?;
    let landing = directory(text(job, "landing_dir")?)?;
    let id = text(job, "job_id")?;
    leaf(id)?;
    let wrap = job["wrap_folder_name"].as_str().unwrap_or_default().trim();
    let expected_wrap = if wrap.is_empty() {
        None
    } else {
        wrap_leaf(wrap)?;
        Some(target.join(wrap))
    };
    let legacy = target.join(id);
    let component = if expected_wrap.as_deref() == Some(landing) {
        wrap
    } else if landing == legacy.as_path() {
        // Pre-D86 jobs (including those with cloud wrap_folder_name) used
        // <target>/<job_id> for local landing; keep that layout recoverable.
        id
    } else {
        return Err(invalid("landing path mismatch"));
    };
    let real = fs::canonicalize(target)?;
    if !roots
        .iter()
        .any(|root| fs::canonicalize(root).is_ok_and(|root| real.starts_with(root)))
        || real
            .components()
            .any(|c| c.as_os_str().eq_ignore_ascii_case(".guangyapan-incomplete"))
    {
        return Err(invalid("target outside allowed roots"));
    }
    match fs::symlink_metadata(landing) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Ok(m) if m.is_dir() && fs::canonicalize(landing)? == real.join(component) => (),
        Err(e) => return Err(e),
        _ => return Err(invalid("invalid landing directory")),
    }
    Ok(landing)
}

fn inspect(path: &Path, size: u64, window: f64, now: SystemTime) -> io::Result<Option<u64>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => m,
        Ok(_) => return Err(invalid("not a regular delivery file")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if fs::canonicalize(path)?.parent()
        != Some(
            fs::canonicalize(path.parent().ok_or_else(|| invalid("missing parent"))?)?.as_path(),
        )
    {
        return Err(invalid("delivery escaped landing directory"));
    }
    let mut marker = path.as_os_str().to_owned();
    marker.push(".aria2");
    match fs::symlink_metadata(marker) {
        Ok(_) => return Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    if metadata.len() == 0
        || (size > 0 && metadata.len() != size)
        || !now
            .duration_since(metadata.modified()?)
            .is_ok_and(|age| age.as_secs_f64() >= window)
    {
        return Ok(None);
    }
    Ok(Some(metadata.len()))
}

pub(super) fn reconcile(
    job: &mut Value,
    roots: &[PathBuf],
    window: f64,
    now: SystemTime,
) -> io::Result<()> {
    let done = job["status"] == "local_done";
    if !matches!(
        job["status"].as_str(),
        Some("cloud_done" | "downloading" | "local_done")
    ) {
        return Ok(());
    }
    if job.get("auto_download").is_some_and(|v| !v.is_boolean()) {
        return Err(invalid("invalid auto_download flag"));
    }
    if job["cloud_done"] != true || job["auto_download"] == false {
        return if done {
            Err(invalid("inconsistent completion state"))
        } else {
            Ok(())
        };
    }
    let landing = landing(job, roots)?;
    let mut files = manifest(job, done)?;
    let mut complete = true;
    for file in &mut files {
        let path = landing.join(text(file, "safe_name")?);
        let size = file["size"]
            .as_u64()
            .ok_or_else(|| invalid("invalid file size"))?;
        match inspect(&path, size, window, now)? {
            Some(bytes) if done => {
                let saved = Path::new(text(file, "path")?);
                if file["state"] != "verified" || saved != path || file["verified_size"] != bytes {
                    return Err(invalid("invalid completed entry"));
                }
            }
            Some(bytes) => {
                file["path"] = json!(path.to_string_lossy().replace('\\', "/"));
                file["state"] = json!("verified");
                file["verified_size"] = json!(bytes);
                file["error"] = json!("");
            }
            None if done => return Err(invalid("completed file no longer verifiable")),
            None => {
                complete = false;
                if file["state"] == "verified" {
                    file["state"] = json!("pending");
                }
                file["verified_size"] = json!(0);
                file["path"] = Value::Null;
            }
        }
    }
    if !done {
        job["files"] = Value::Array(files);
        if complete {
            job["status"] = json!("local_done");
            job["last_error"] = json!("");
            job["can_retry"] = json!(false);
        } else {
            job["status"] = json!("downloading");
        }
    }
    Ok(())
}

fn manifest(job: &Value, done: bool) -> io::Result<Vec<Value>> {
    let delivered = job["delivered_files"]
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| invalid("missing delivery manifest"))?;
    let mut files = job["files"]
        .as_array()
        .cloned()
        .ok_or_else(|| invalid("invalid file entries"))?;
    if files.is_empty() && !done {
        // Only recover unambiguous leaf names; never invent a renamed download.
        for item in delivered {
            let name = text(item, "file_name")?;
            leaf(name)?;
            files.push(json!({
                "file_id": item["file_id"], "file_name": name, "safe_name": name,
                "size": item["size"], "state": "pending", "path": null,
                "verified_size": 0, "error": "", "transfer_task_id": "", "requeues": 0,
            }));
        }
    }
    if files.len() != delivered.len() {
        return Err(invalid("incomplete manifest"));
    }
    let mut names = HashSet::new();
    let mut ids = HashSet::new();
    for (file, item) in files.iter().zip(delivered) {
        let name = text(file, "safe_name")?;
        leaf(name)?;
        let id = text(file, "file_id")?;
        let size = file["size"]
            .as_u64()
            .ok_or_else(|| invalid("invalid file size"))?;
        if !names.insert(name.to_lowercase())
            || !ids.insert(id.to_owned())
            || item["file_id"] != id
            || item["size"] != size
            || text(file, "file_name")? != text(item, "file_name")?
        {
            return Err(invalid("ambiguous delivery manifest"));
        }
    }
    Ok(files)
}

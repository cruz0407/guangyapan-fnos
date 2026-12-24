use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

struct Fixture {
    dir: PathBuf,
    root: PathBuf,
    jobs: PathBuf,
    movie: PathBuf,
    config: Value,
    data: Value,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "gy-restart-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let root = dir.join("out");
        let landing = root.join("gy-one");
        fs::create_dir_all(&landing).unwrap();
        let movie = landing.join("movie.mp4");
        let jobs = dir.join("integration_jobs.json");
        let config = json!({"enabled":true,"stability_seconds":0});
        let data = json!({"version":1,"unknown":true,"jobs":[{
            "job_id":"gy-one","client_id":"client-fixture","name":"movie","magnet":"secret","future":1,
            "target_dir":root,"landing_dir":landing,"status":"downloading","cloud_done":true,
            "delivered_files":[{"file_id":"f1","file_name":"movie.mp4","size":10}],
            "files":[{"file_id":"f1","file_name":"movie.mp4","safe_name":"movie.mp4","size":10,
                "state":"pending","path":null,"verified_size":0,"future":"preserve"}]
        }]});
        Self {
            dir,
            root,
            jobs,
            movie,
            config,
            data,
        }
    }
    fn seed(&self) {
        fs::write(&self.jobs, self.data.to_string()).unwrap();
    }
    fn open(&self) -> io::Result<JobStore> {
        JobStore::open(
            &self.dir.join("config.json"),
            &self.config,
            std::slice::from_ref(&self.root),
        )
        .map(Option::unwrap)
    }
    fn complete(&self) {
        fs::write(&self.movie, b"0123456789").unwrap();
    }
    fn query(&self) -> Value {
        self.open().unwrap().get_job("gy-one").unwrap().unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn partial_marker_size_and_missing_never_deliver() {
    let f = Fixture::new();
    f.seed();
    let marker = f.movie.with_extension("mp4.aria2");
    for bytes in [None, Some(&b"1234"[..]), Some(&b"0123456789"[..])] {
        if let Some(bytes) = bytes {
            fs::write(&f.movie, bytes).unwrap();
        }
        if bytes.is_some_and(|b| b.len() == 10) {
            fs::write(&marker, b"state").unwrap();
        }
        let job = f.query();
        assert_eq!(job["status"], "downloading");
        assert_eq!(job["progress"]["verified_files"], 0);
        assert_eq!(job["progress"]["percent"], 0);
        assert!(job["files"][0]["path"].is_null());
    }
}

#[test]
fn restart_commits_once_preserving_private_data_only_on_disk() {
    let f = Fixture::new();
    f.seed();
    f.complete();
    let mut store = f.open().unwrap();
    let snapshot = fs::read(&f.jobs).unwrap();
    let saved: Value = serde_json::from_slice(&snapshot).unwrap();
    assert_eq!(saved["jobs"][0]["status"], "local_done");
    assert!(saved["jobs"][0]["completed_at"].is_number());
    assert_eq!(saved["unknown"], true);
    assert_eq!(saved["jobs"][0]["future"], 1);
    assert_eq!(saved["jobs"][0]["files"][0]["future"], "preserve");
    let job = store.get_job("gy-one").unwrap().unwrap();
    assert_eq!(job["progress"]["verified_files"], 1);
    assert_eq!(job["progress"]["percent"], 100);
    assert_eq!(job["files"][0]["verified_size"], 10);
    assert_eq!(
        fs::canonicalize(job["files"][0]["path"].as_str().unwrap()).unwrap(),
        fs::canonicalize(&f.movie).unwrap()
    );
    assert!(!job.to_string().contains("secret"));
    assert!(job.get("future").is_none());
    assert_eq!(f.query(), job);
    assert_eq!(fs::read(&f.jobs).unwrap(), snapshot);
    assert!(store.get_job("missing").unwrap().is_none());
}

#[test]
fn stability_window_rechecks_without_sleep() {
    let mut f = Fixture::new();
    f.config["stability_seconds"] = json!(30);
    f.seed();
    f.complete();
    let mut store = f.open().unwrap();
    assert_eq!(
        store.get_job("gy-one").unwrap().unwrap()["status"],
        "downloading"
    );
    fs::File::options()
        .write(true)
        .open(&f.movie)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(60))
        .unwrap();
    assert_eq!(
        store.get_job("gy-one").unwrap().unwrap()["status"],
        "local_done"
    );
}

#[test]
fn invalid_store_and_unsafe_paths_do_not_overwrite() {
    let mut f = Fixture::new();
    f.complete();
    for bad in [
        "{",
        r#"{"version":1,"jobs":{}}"#,
        r#"{"version":2,"jobs":[]}"#,
    ] {
        fs::write(&f.jobs, bad).unwrap();
        assert!(f.open().is_err());
        assert_eq!(fs::read_to_string(&f.jobs).unwrap(), bad);
    }
    for name in [
        "../movie.mp4",
        "..\\movie.mp4",
        "/movie.mp4",
        "movie.mp4.tmp",
        "movie.mp4.aria2",
    ] {
        f.data["jobs"][0]["files"][0]["safe_name"] = json!(name);
        f.seed();
        assert!(f.open().is_err(), "{name}");
        assert_eq!(fs::read_to_string(&f.jobs).unwrap(), f.data.to_string());
    }
    f.data["jobs"][0]["files"][0]["safe_name"] = json!("movie.mp4");
    f.seed();
    assert!(
        JobStore::open(
            &f.dir.join("config.json"),
            &f.config,
            std::slice::from_ref(&f.dir.join("other"))
        )
        .is_err()
    );
}

#[test]
fn all_files_required_and_stale_verified_state_is_not_trusted() {
    let mut f = Fixture::new();
    f.complete();
    let job = &mut f.data["jobs"][0];
    job["files"].as_array_mut().unwrap().push(json!({"file_id":"f2","file_name":"second","safe_name":"second","size":2,"state":"verified","path":"outside"}));
    job["delivered_files"]
        .as_array_mut()
        .unwrap()
        .push(json!({"file_id":"f2","file_name":"second","size":2}));
    f.seed();
    let job = f.query();
    assert_eq!(job["progress"]["percent"], 50);
    assert!(job["files"][1]["path"].is_null());
    fs::write(f.movie.with_file_name("second"), b"ok").unwrap();
    assert_eq!(f.query()["status"], "local_done");
}

#[test]
fn external_corruption_must_not_be_overwritten_by_a_later_transition() {
    let f = Fixture::new();
    f.seed();
    let mut store = f.open().unwrap();
    f.complete();
    fs::write(&f.jobs, b"broken").unwrap();
    assert!(store.get_job("gy-one").is_err());
    assert_eq!(fs::read(&f.jobs).unwrap(), b"broken");
    f.seed();
    assert_eq!(
        store.get_job("gy-one").unwrap().unwrap()["status"],
        "local_done"
    );
}

#[test]
fn failed_rename_does_not_commit_or_leave_temporary_files() {
    let f = Fixture::new();
    f.seed();
    let mut store = f.open().unwrap();
    f.complete();
    fs::remove_file(&f.jobs).unwrap();
    fs::create_dir(&f.jobs).unwrap();
    assert!(store.reconcile_all().is_err());
    assert_eq!(store.data["jobs"][0]["status"], "downloading");
    assert_eq!(fs::read_dir(&f.dir).unwrap().count(), 2);
}

#[test]
fn missing_manifest_entry_or_non_regular_file_cannot_complete() {
    let mut f = Fixture::new();
    f.complete();
    f.data["jobs"][0]["delivered_files"]
        .as_array_mut()
        .unwrap()
        .push(json!({"file_id":"f2","file_name":"other","size":5}));
    f.seed();
    assert!(f.open().is_err());
    f.data["jobs"][0]["delivered_files"]
        .as_array_mut()
        .unwrap()
        .pop();
    f.seed();
    fs::remove_file(&f.movie).unwrap();
    fs::create_dir(&f.movie).unwrap();
    assert!(f.open().is_err());
}

#[test]
fn missing_store_disabled_config_and_explicit_store() {
    let mut f = Fixture::new();
    assert!(
        JobStore::open(&f.dir.join("config.json"), &Value::Null, &[f.root.clone()])
            .unwrap()
            .is_none()
    );
    assert!(f.open().unwrap().get_job("gy-one").unwrap().is_none());
    assert!(!f.jobs.exists());
    f.jobs = f.dir.join("custom.json");
    f.config["jobs_file"] = json!(f.jobs);
    f.data["jobs"][0]["files"] = json!([]);
    f.data["jobs"][0]["status"] = json!("cloud_done");
    f.complete();
    f.seed();
    assert_eq!(f.query()["status"], "local_done");
}

#[cfg(unix)]
#[test]
fn symlink_file_and_redirected_landing_are_rejected() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    f.seed();
    let outside = f.dir.join("outside");
    fs::write(&outside, b"0123456789").unwrap();
    symlink(&outside, &f.movie).unwrap();
    assert!(f.open().is_err());
    fs::remove_file(&f.movie).unwrap();
    let landing = f.movie.parent().unwrap();
    fs::remove_dir(landing).unwrap();
    symlink(&f.dir, landing).unwrap();
    assert!(f.open().is_err());
}

#[test]
fn cancelled_failed_and_cloud_only_do_not_advance() {
    let mut f = Fixture::new();
    f.complete();
    for status in ["cancelled", "failed", "cloud_pending"] {
        f.data["jobs"][0]["status"] = json!(status);
        f.seed();
        assert_eq!(f.query()["status"], status);
        assert_eq!(fs::read_to_string(&f.jobs).unwrap(), f.data.to_string());
    }
}

use super::*;
use std::sync::{
    Barrier,
    atomic::{AtomicUsize, Ordering},
};

#[test]
fn default_key_matches_python_non_ascii_selection() {
    let chosen = json!({"file_indexes":[],"file_names":["视频.mp4"]});
    assert_eq!(
        legacy_key(&"A".repeat(40), &chosen, "/tmp/out"),
        "8d438bf0235398f5e49319e9d1ef7d3eed35df636c11553def1220e42a6a5e62"
    );
}

struct Fixture {
    dir: PathBuf,
    shared: Shared,
    body: Value,
    client: AuthClient,
}
impl Fixture {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("gy-command-{:016x}", random().unwrap()));
        fs::create_dir(&dir).unwrap();
        let body = json!({"magnet":format!("magnet:?xt=urn:btih:{}","A".repeat(40)),"target_dir":dir,"auto_download":false});
        let shared = Mutex::new(Self::open(&dir));
        let client = AuthClient {
            client_id: "client-test".into(),
            client_name: "JavSP".into(),
            approved_dir: slash(&dir),
        };
        Self {
            dir,
            shared,
            body,
            client,
        }
    }
    fn open(dir: &Path) -> Option<JobStore> {
        JobStore::open(
            &dir.join("config.json"),
            &json!({"enabled":true,"max_attempts":1,"stability_seconds":0}),
            &[dir.to_path_buf()],
        )
        .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn cancellation_during_poll_cannot_be_undone_by_late_cloud_success() {
    struct Cancelling<'a>(&'a Shared);
    impl Cloud for Cancelling<'_> {
        fn post(&self, endpoint: &str, _: Value) -> std::result::Result<Value, String> {
            match endpoint {
                "v1/resolve_res" => Ok(json!({})),
                "v1/create_task" => Ok(json!({"taskId":"task"})),
                "v1/list_task" => {
                    let mut guard = self.0.try_lock().expect("poll held the store lock");
                    let store = guard.as_mut().unwrap();
                    let id = store.jobs()[0]["job_id"].as_str().unwrap().to_owned();
                    cancel(store, &id, "client-test").unwrap();
                    Ok(
                        json!({"list":[{"taskId":"task","status":2,"fileId":"f1","fileName":"video.mp4","fileSize":4}]}),
                    )
                }
                _ => panic!("unexpected endpoint"),
            }
        }
    }
    let f = Fixture::new();
    let (_, payload) = create(&f.shared, &f.body, &Cancelling(&f.shared), &f.client).unwrap();
    assert_eq!(payload["job"]["status"], "cancelled");
    assert_eq!(
        Fixture::open(&f.dir).unwrap().jobs()[0]["status"],
        "cancelled"
    );
}

#[test]
fn unsafe_cloud_leaf_never_poisoned_the_store() {
    let f = Fixture::new();
    let mut job = prepare(&f.body, &f.client).unwrap();
    job["auto_download"] = json!(true);
    cloud::apply_task(
        &mut job,
        &json!({"status":2,"fileId":"bad","fileName":"../outside","fileSize":10}),
    );
    assert_eq!(job["status"], "failed");
    assert_eq!(job["cloud_done"], false);
    locked(&f.shared, |s| s.save(job)).unwrap();
    assert_eq!(Fixture::open(&f.dir).unwrap().jobs()[0]["status"], "failed");
}

struct Fake<'a> {
    shared: &'a Shared,
    rendezvous: Option<Barrier>,
    submissions: AtomicUsize,
    fail: bool,
}
impl<'a> Fake<'a> {
    fn new(shared: &'a Shared) -> Self {
        Self {
            shared,
            rendezvous: None,
            submissions: AtomicUsize::new(0),
            fail: false,
        }
    }
}
impl Cloud for Fake<'_> {
    fn post(&self, endpoint: &str, _body: Value) -> std::result::Result<Value, String> {
        match endpoint {
            "v1/resolve_res" => {
                if let Some(barrier) = &self.rendezvous {
                    barrier.wait();
                }
                Ok(json!({}))
            }
            "v1/create_task" => {
                self.submissions.fetch_add(1, Ordering::SeqCst);
                if self.rendezvous.is_none() {
                    assert!(
                        self.shared.try_lock().is_ok(),
                        "network ran under store lock"
                    );
                }
                if self.fail {
                    return Err("quota".into());
                }
                Ok(json!({"taskId":"cloud-one"}))
            }
            "v1/list_task" => Ok(
                json!({"list":[{"taskId":"cloud-one","status":2,"fileId":"file-one","fileName":"video.mp4","fileSize":4}]}),
            ),
            _ => panic!("unexpected cloud command {endpoint}"),
        }
    }
}

#[test]
fn concurrent_creates_reserve_before_submit_and_survive_restart() {
    let f = Fixture::new();
    let mut cloud = Fake::new(&f.shared);
    cloud.rendezvous = Some(Barrier::new(2));
    let (one, two) = std::thread::scope(|scope| {
        let a = scope.spawn(|| create(&f.shared, &f.body, &cloud, &f.client).unwrap());
        let b = scope.spawn(|| create(&f.shared, &f.body, &cloud, &f.client).unwrap());
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_eq!(one.0 + two.0, 401);
    assert_eq!(one.1["job"]["job_id"], two.1["job"]["job_id"]);
    assert_eq!(cloud.submissions.load(Ordering::SeqCst), 1);
    let restarted = Mutex::new(Fixture::open(&f.dir));
    let second = Fake::new(&restarted);
    let duplicate = create(&restarted, &f.body, &second, &f.client).unwrap();
    assert_eq!(duplicate.0, 200);
    assert_eq!(duplicate.1["job"]["status"], "cloud_done");
    assert_eq!(second.submissions.load(Ordering::SeqCst), 0);
}

#[test]
fn retry_failure_consumes_budget_and_remains_failed_on_disk() {
    let f = Fixture::new();
    let mut cloud = Fake::new(&f.shared);
    cloud.fail = true;
    assert_eq!(
        create(&f.shared, &f.body, &cloud, &f.client).unwrap_err().0,
        502
    );
    let id = locked(&f.shared, |s| {
        Ok(s.jobs()[0]["job_id"].as_str().unwrap().to_owned())
    })
    .unwrap();
    assert_eq!(
        retry(&f.shared, &id, &cloud, "client-test").unwrap_err().0,
        502
    );
    let restarted = Mutex::new(Fixture::open(&f.dir));
    assert_eq!(
        retry(&restarted, &id, &cloud, "client-test").unwrap_err().0,
        409
    );
    assert_eq!(cloud.submissions.load(Ordering::SeqCst), 2);
    let job = locked(&restarted, |s| s.find(&id)).unwrap();
    assert_eq!(job["attempts"], 1);
    assert_eq!(job["status"], "failed");
}

#[test]
fn failed_cancel_persistence_rolls_back_landing() {
    let f = Fixture::new();
    let cloud = Fake::new(&f.shared);
    let (_, payload) = create(&f.shared, &f.body, &cloud, &f.client).unwrap();
    let job = &payload["job"];
    let path = Path::new(job["landing_dir"].as_str().unwrap());
    fs::create_dir(path).unwrap();
    fs::write(path.join("file.part"), b"partial").unwrap();
    fs::write(f.dir.join("integration_jobs.json"), b"modified externally").unwrap();
    let id = job["job_id"].as_str().unwrap();
    assert_eq!(
        locked(&f.shared, |s| cancel(s, id, "client-test"))
            .unwrap_err()
            .0,
        500
    );
    assert_eq!(fs::read(path.join("file.part")).unwrap(), b"partial");
    assert_eq!(
        locked(&f.shared, |s| s.find(id)).unwrap()["status"],
        "cloud_done"
    );
}

#[test]
fn malformed_input_fails_before_resolve() {
    struct NoCloud;
    impl Cloud for NoCloud {
        fn post(&self, _: &str, _: Value) -> std::result::Result<Value, String> {
            panic!("cloud called")
        }
    }
    let f = Fixture::new();
    for (key, value) in [
        ("magnet", json!("bad")),
        ("selection", json!({"file_indexes":[false]})),
        ("idempotency_key", json!(" ")),
        ("target_dir", json!(f.dir.join(".."))),
    ] {
        let mut body = f.body.clone();
        body[key] = value;
        assert!(create(&f.shared, &body, &NoCloud, &f.client).is_err());
    }
    assert!(!f.dir.join("integration_jobs.json").exists());
}

#[test]
fn d46_create_validation_messages_match_legacy_integration_py() {
    let f = Fixture::new();
    let good_magnet = format!("magnet:?xt=urn:btih:{}", "A".repeat(40));
    let dir_text = f.dir.to_string_lossy().replace('\\', "/");
    let cases: Vec<(Value, u16, &str)> = vec![
        (json!({"target_dir": dir_text}), 400, "磁力链接不能为空"),
        (
            json!({"magnet": 123, "target_dir": dir_text}),
            400,
            "磁力链接不能为空",
        ),
        (
            json!({"magnet": "http://example", "target_dir": dir_text}),
            400,
            "仅支持磁力链接 (magnet:)",
        ),
        (
            json!({"magnet": "magnet:?xt=urn:btih:short", "target_dir": dir_text}),
            400,
            "磁力链接缺少有效的 btih",
        ),
        (
            json!({"magnet": format!("magnet:?xt=urn:btih:{}", "A".repeat(9000)), "target_dir": dir_text}),
            400,
            "磁力链接过长",
        ),
        (
            json!({"magnet": good_magnet, "selection": 5, "target_dir": dir_text}),
            400,
            "selection 格式无效",
        ),
        (
            json!({"magnet": good_magnet, "selection": {"file_indexes": "x"}, "target_dir": dir_text}),
            400,
            "selection.file_indexes 必须是最多 1000 项的数组",
        ),
        (
            json!({"magnet": good_magnet, "selection": {"file_indexes": [true]}, "target_dir": dir_text}),
            400,
            "selection.file_indexes 必须是非负整数",
        ),
        (
            json!({"magnet": good_magnet, "selection": {"file_indexes": [-1]}, "target_dir": dir_text}),
            400,
            "selection.file_indexes 必须是非负整数",
        ),
        (
            json!({"magnet": good_magnet, "selection": {"file_names": [1]}, "target_dir": dir_text}),
            400,
            "selection.file_names 必须是非空字符串",
        ),
        (
            json!({"magnet": good_magnet, "selection": {"file_names": "x"}, "target_dir": dir_text}),
            400,
            "selection.file_names 必须是最多 1000 项的数组",
        ),
        (
            json!({"magnet": good_magnet, "target_dir": "relative/path"}),
            400,
            "target_dir 必须是绝对路径",
        ),
        (
            json!({"magnet": good_magnet, "target_dir": format!("{dir_text}\0")}),
            400,
            "target_dir 非法",
        ),
        (
            json!({"magnet": good_magnet, "target_dir": format!("{dir_text}/../x")}),
            403,
            "target_dir 不允许包含 ..",
        ),
        (
            json!({"magnet": good_magnet, "target_dir": dir_text, "idempotency_key": "   "}),
            400,
            "idempotency_key 无效",
        ),
    ];
    for (body, status, expected) in cases {
        let err = prepare(&body, &f.client)
            .err()
            .unwrap_or_else(|| panic!("expected failure {expected} for {body}"));
        assert_eq!(err.0, status, "{}", err.2);
        assert!(err.2 == expected, "expected {expected:?}, got {:?}", err.2);
    }
    // target_dir is optional now: the server forces the client's approved dir.
    let defaulted = prepare(&json!({"magnet": good_magnet}), &f.client).unwrap();
    assert_eq!(defaulted["target_dir"], json!(slash(&f.dir)));
    assert_eq!(defaulted["client_id"], json!("client-test"));
    let outside = std::env::temp_dir();
    let err = prepare(
        &json!({"magnet": good_magnet, "target_dir": outside}),
        &f.client,
    )
    .unwrap_err();
    assert_eq!(err.0, 403);
    assert_eq!(err.2, "target_dir 不在允许的下载根目录内");
    let bad_client = AuthClient {
        client_id: "client-test".into(),
        client_name: "JavSP".into(),
        approved_dir: format!("{dir_text}/missing"),
    };
    let err = prepare(&json!({"magnet": good_magnet}), &bad_client).unwrap_err();
    assert_eq!(err.0, 403);
    assert_eq!(err.2, "客户端批准目录不可用");
}

#[test]
fn job_access_is_scoped_per_client_and_other_clients_get_404() {
    let f = Fixture::new();
    let cloud = Fake::new(&f.shared);
    let (_, payload) = create(&f.shared, &f.body, &cloud, &f.client).unwrap();
    let id = payload["job"]["job_id"].as_str().unwrap().to_string();
    let other = AuthClient {
        client_id: "client-other".into(),
        client_name: "Other".into(),
        approved_dir: slash(&f.dir),
    };
    assert!(
        locked(
            &f.shared,
            |s| Ok(s.get_job_for_client(&id, "client-other")?)
        )
        .unwrap()
        .is_none()
    );
    assert!(
        locked(&f.shared, |s| Ok(s.get_job_for_client(&id, "client-test")?))
            .unwrap()
            .is_some()
    );
    assert_eq!(
        retry(&f.shared, &id, &cloud, "client-other").unwrap_err().0,
        404
    );
    assert_eq!(
        locked(&f.shared, |s| cancel(s, &id, "client-other"))
            .unwrap_err()
            .0,
        404
    );
    assert_eq!(other.client_id, "client-other");
    let query = std::collections::HashMap::new();
    let (_, listed) = execute(&f.shared, Action::List, json!({}), query.clone(), &other);
    assert_eq!(listed["jobs"].as_array().unwrap().len(), 0);
    let (_, listed) = execute(&f.shared, Action::List, json!({}), query, &f.client);
    assert_eq!(listed["jobs"].as_array().unwrap().len(), 1);
}

#[cfg(unix)]
#[test]
fn symlink_target_dir_is_rejected_even_when_it_points_to_approved_dir() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let link = f.dir.join("alias");
    symlink(&f.dir, &link).unwrap();
    let good_magnet = format!("magnet:?xt=urn:btih:{}", "A".repeat(40));
    let err = prepare(
        &json!({"magnet": good_magnet, "target_dir": link}),
        &f.client,
    )
    .unwrap_err();
    assert_eq!(err.0, 403);
    assert_eq!(err.2, "target_dir 不允许包含符号链接");
}

#[test]
fn d75_create_without_account_or_isolation_returns_login_prompt() {
    let f = Fixture::new();
    let (status, payload) = execute(
        &f.shared,
        Action::Create,
        f.body.clone(),
        std::collections::HashMap::new(),
        &f.client,
    );
    assert_eq!(status, 502);
    assert_eq!(payload["code"], json!("upstream"));
    assert_eq!(payload["error"], json!(cloud::NOT_LOGGED_IN));
    assert!(!payload.to_string().contains("未配置隔离代理"));
    assert_eq!(Fixture::open(&f.dir).unwrap().jobs().len(), 0);
}

#[test]
fn d75_retry_without_account_does_not_consume_attempts() {
    let f = Fixture::new();
    let mut cloud = Fake::new(&f.shared);
    cloud.fail = true;
    assert_eq!(
        create(&f.shared, &f.body, &cloud, &f.client).unwrap_err().0,
        502
    );
    let id = locked(&f.shared, |s| {
        Ok(s.jobs()[0]["job_id"].as_str().unwrap().to_owned())
    })
    .unwrap();
    let (status, payload) = execute(
        &f.shared,
        Action::Retry(id.clone()),
        json!({}),
        std::collections::HashMap::new(),
        &f.client,
    );
    assert_eq!(status, 502);
    assert_eq!(payload["error"], json!(cloud::NOT_LOGGED_IN));
    let job = locked(&f.shared, |s| s.find(&id)).unwrap();
    assert_eq!(job["attempts"], 0);
    assert_eq!(job["status"], "failed");
    assert_eq!(job["can_retry"], true);
}

#[test]
fn d75_refresh_without_account_stays_cloud_pending_without_crashing() {
    let f = Fixture::new();
    let mut job = prepare(&f.body, &f.client).unwrap();
    job["status"] = json!("cloud_pending");
    job["cloud_task_id"] = json!("cloud-task-pending");
    let id = text(&job, "job_id").unwrap().to_owned();
    locked(&f.shared, |s| s.save(job)).unwrap();
    assert!(refresh(&f.shared, &id).is_ok());
    let job = locked(&f.shared, |s| s.find(&id)).unwrap();
    assert_eq!(job["status"], "cloud_pending");
    assert_eq!(job["cloud_task_id"], "cloud-task-pending");
}

#[test]
fn d75_command_transport_prefers_account_client_for_create_retry_refresh() {
    let f = Fixture::new();
    let configured = guangyapan_hash::cloud::CloudClient::from_env(&json!({
        "access_token": "synthetic-access",
        "refresh_token": "",
    }))
    .expect("client construction performs no network access");
    let mut store = Fixture::open(&f.dir).unwrap();
    let mut scheduler = crate::transfers::exec::Scheduler::unavailable(
        std::sync::Arc::new(crate::transfers::TransferQueue::new()),
        1,
    );
    scheduler.integration_cloud = Some(configured);
    store.transfers = Some(scheduler);
    *f.shared.lock().unwrap() = Some(store);
    let selection = JobCloud { shared: &f.shared };
    assert!(matches!(
        selection.transport().expect("account transport"),
        cloud::Transport::Account(_)
    ));
    assert!(selection.preflight().is_ok());
}

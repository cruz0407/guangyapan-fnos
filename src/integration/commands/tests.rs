use super::*;
use std::sync::{
    Barrier,
    atomic::{AtomicUsize, Ordering},
};

#[test]
fn default_key_matches_python_non_ascii_selection() {
    let chosen = json!({"file_indexes":[],"file_names":["视频.mp4"]});
    assert_eq!(
        legacy_key("client-test", &"A".repeat(40), &chosen, "/tmp/out"),
        "656f19210b08fb8f8c88154a27dec698691ba7f799d584c35517f4e7794d660c"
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

// ---------------- D77: resolve defaults, selection and wrap-folder ----------------

struct D77Cloud {
    resolve: Value,
    folder_calls: std::sync::Mutex<Vec<(String, String)>>,
    calls: std::sync::Mutex<Vec<(String, Value)>>,
    folder_fail: std::sync::atomic::AtomicBool,
    create_fail: std::sync::atomic::AtomicBool,
}

impl D77Cloud {
    fn new(resolve: Value) -> Self {
        Self {
            resolve,
            folder_calls: std::sync::Mutex::new(Vec::new()),
            calls: std::sync::Mutex::new(Vec::new()),
            folder_fail: std::sync::atomic::AtomicBool::new(false),
            create_fail: std::sync::atomic::AtomicBool::new(false),
        }
    }

    fn bodies(&self, endpoint: &str) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| name == endpoint)
            .map(|(_, body)| body.clone())
            .collect()
    }
}

impl Cloud for D77Cloud {
    fn post(&self, endpoint: &str, body: Value) -> std::result::Result<Value, String> {
        self.calls.lock().unwrap().push((endpoint.to_owned(), body));
        match endpoint {
            "v1/resolve_res" => Ok(self.resolve.clone()),
            "v1/create_task" => {
                if self.create_fail.load(Ordering::SeqCst) {
                    Err("create failed".into())
                } else {
                    Ok(json!({"taskId":"cloud-d77"}))
                }
            }
            "v1/list_task" => Ok(json!({"list":[]})),
            "v2/retry_task" => Ok(json!({})),
            _ => Err("unexpected endpoint".into()),
        }
    }

    fn ensure_folder(&self, name: &str, parent: &str) -> std::result::Result<String, String> {
        self.folder_calls
            .lock()
            .unwrap()
            .push((name.to_owned(), parent.to_owned()));
        if self.folder_fail.load(Ordering::SeqCst) {
            return Err("云端请求失败: token SECRET".into());
        }
        Ok("dir-wrap".into())
    }
}

fn d77_resolve_three() -> Value {
    json!({"btResInfo":{"fileName":"Pack","subfiles":[
        {"fileIndex":0,"fileName":"A.mp4","fileSize":10},
        {"fileIndex":1,"fileName":"B.mp4","fileSize":20},
        {"fileIndex":2,"fileName":"C.mp4","fileSize":30},
    ],"excludeIndices":[1]}})
}

#[test]
fn d77_create_defaults_to_resolved_selected_indexes_and_excludes_unselected() {
    let f = Fixture::new();
    let cloud = D77Cloud::new(d77_resolve_three());
    let body = json!({
        "magnet": format!("magnet:?xt=urn:btih:{}", "A".repeat(40)),
        "target_dir": f.dir,
        "auto_download": false,
    });
    let (status, payload) = create(&f.shared, &body, &cloud, &f.client).unwrap();
    assert_eq!(status, 201);
    assert_eq!(cloud.bodies("v1/resolve_res").len(), 1);
    assert_eq!(cloud.bodies("v1/create_task").len(), 1);
    assert_eq!(
        cloud.bodies("v1/create_task")[0]["fileIndexes"],
        json!([0, 2]),
        "default selection must follow resolve selected flags from excludeIndices"
    );
    let id = payload["job"]["job_id"].as_str().unwrap();
    let job = locked(&f.shared, |s| s.find(id)).unwrap();
    assert_eq!(
        job["expected_files"],
        json!([
            {"file_index":0,"file_name":"A.mp4","size":10},
            {"file_index":2,"file_name":"C.mp4","size":30}
        ]),
        "expected_files must contain only resolved selected files"
    );
    assert_eq!(job["wrap_folder_name"], "");
    assert_eq!(job["cloud_wrap_folder_id"], "");
}

#[test]
fn d77_explicit_selection_overrides_resolved_defaults() {
    let f = Fixture::new();
    let cloud = D77Cloud::new(d77_resolve_three());
    let mut by_index = f.body.clone();
    by_index["selection"] = json!({"file_indexes":[1]});
    let (status, payload) = create(&f.shared, &by_index, &cloud, &f.client).unwrap();
    assert_eq!(status, 201);
    assert_eq!(cloud.bodies("v1/create_task")[0]["fileIndexes"], json!([1]));
    let id = payload["job"]["job_id"].as_str().unwrap();
    let job = locked(&f.shared, |s| s.find(id)).unwrap();
    assert_eq!(
        job["expected_files"],
        json!([{"file_index":1,"file_name":"B.mp4","size":20}])
    );

    let mut by_name = f.body.clone();
    by_name["magnet"] = json!(format!("magnet:?xt=urn:btih:{}", "B".repeat(40)));
    by_name["selection"] = json!({"file_names":["C.mp4"]});
    let (status, payload) = create(&f.shared, &by_name, &cloud, &f.client).unwrap();
    assert_eq!(status, 201);
    assert_eq!(cloud.bodies("v1/create_task")[1]["fileIndexes"], json!([2]));
    let id = payload["job"]["job_id"].as_str().unwrap();
    let job = locked(&f.shared, |s| s.find(id)).unwrap();
    assert_eq!(
        job["expected_files"],
        json!([{"file_index":2,"file_name":"C.mp4","size":30}])
    );
}

#[test]
fn d77_wrap_folder_single_file_sanitizes_and_targets_folder() {
    let f = Fixture::new();
    let cloud = D77Cloud::new(d77_resolve_three());
    let mut body = f.body.clone();
    body["selection"] = json!({"file_indexes":[0]});
    body["cloud_parent_id"] = json!("parent-root");
    body["wrap_folder_name"] = json!(" a/b:c*?\"<>|\r\n ");
    let (status, payload) = create(&f.shared, &body, &cloud, &f.client).unwrap();
    assert_eq!(status, 201);
    assert_eq!(
        *cloud.folder_calls.lock().unwrap(),
        vec![("a_b_c_".to_owned(), "parent-root".to_owned())]
    );
    let create_body = &cloud.bodies("v1/create_task")[0];
    assert_eq!(create_body["parentId"], "dir-wrap");
    assert_eq!(create_body["fileIndexes"], json!([0]));
    let id = payload["job"]["job_id"].as_str().unwrap();
    let job = locked(&f.shared, |s| s.find(id)).unwrap();
    assert_eq!(job["wrap_folder_name"], "a_b_c_");
    assert_eq!(job["cloud_wrap_folder_id"], "dir-wrap");
}

#[test]
fn d77_wrap_folder_without_subfiles_is_allowed_and_multi_selection_is_rejected() {
    let f = Fixture::new();
    let cloud = D77Cloud::new(json!({"btResInfo":{"fileName":"Single","subfiles":[]}}));
    let mut body = f.body.clone();
    body["wrap_folder_name"] = json!("SingleWrap");
    let (status, payload) = create(&f.shared, &body, &cloud, &f.client).unwrap();
    assert_eq!(status, 201);
    assert_eq!(
        *cloud.folder_calls.lock().unwrap(),
        vec![("SingleWrap".to_owned(), String::new())]
    );
    let create_body = &cloud.bodies("v1/create_task")[0];
    assert_eq!(create_body["parentId"], "dir-wrap");
    assert!(create_body.get("fileIndexes").is_none());
    let id = payload["job"]["job_id"].as_str().unwrap();
    let job = locked(&f.shared, |s| s.find(id)).unwrap();
    assert_eq!(job["expected_files"], json!([]));

    let f2 = Fixture::new();
    let cloud2 = D77Cloud::new(d77_resolve_three());
    let mut multi = f2.body.clone();
    multi["wrap_folder_name"] = json!("MultiWrap");
    let error = create(&f2.shared, &multi, &cloud2, &f2.client).unwrap_err();
    assert_eq!(error.0, 400);
    assert_eq!(error.1, "bad_request");
    assert!(error.2.contains("同名文件夹"), "{}", error.2);
    assert_eq!(cloud2.bodies("v1/create_task").len(), 0);
    assert!(cloud2.folder_calls.lock().unwrap().is_empty());
    assert_eq!(Fixture::open(&f2.dir).unwrap().jobs().len(), 0);
}

#[test]
fn d77_wrap_folder_failure_is_safe_and_retry_reuses_folder_id() {
    let f = Fixture::new();
    let cloud = D77Cloud::new(d77_resolve_three());
    cloud.folder_fail.store(true, Ordering::SeqCst);
    let mut body = f.body.clone();
    body["selection"] = json!({"file_indexes":[0]});
    body["cloud_parent_id"] = json!("root-parent");
    body["wrap_folder_name"] = json!("WrapX");
    let error = create(&f.shared, &body, &cloud, &f.client).unwrap_err();
    assert_eq!(error.0, 502);
    assert_eq!(error.1, "upstream");
    assert!(error.2.contains("创建同名文件夹失败"), "{}", error.2);
    assert!(!error.2.contains("SECRET"), "{}", error.2);
    assert_eq!(cloud.bodies("v1/create_task").len(), 0);
    let job = locked(&f.shared, |s| Ok(s.jobs()[0].clone())).unwrap();
    let id = job["job_id"].as_str().unwrap().to_owned();
    assert_eq!(job["status"], "failed");
    assert_eq!(job["can_retry"], true);
    assert_eq!(job["cloud_wrap_folder_id"], "");

    cloud.folder_fail.store(false, Ordering::SeqCst);
    let (status, payload) = retry(&f.shared, &id, &cloud, "client-test").unwrap();
    assert_eq!(status, 200);
    assert_eq!(
        cloud.folder_calls.lock().unwrap().as_slice(),
        [
            ("WrapX".to_owned(), "root-parent".to_owned()),
            ("WrapX".to_owned(), "root-parent".to_owned())
        ]
    );
    assert_eq!(cloud.bodies("v1/create_task")[0]["parentId"], "dir-wrap");
    let job = locked(&f.shared, |s| s.find(&id)).unwrap();
    assert_eq!(job["cloud_wrap_folder_id"], "dir-wrap");
    assert_eq!(payload["job"]["cloud_task_id"], "cloud-d77");
}

#[test]
fn d77_retry_reuses_created_folder_without_recreating() {
    let f = Fixture::new();
    let cloud = D77Cloud::new(d77_resolve_three());
    cloud.create_fail.store(true, Ordering::SeqCst);
    let mut body = f.body.clone();
    body["selection"] = json!({"file_indexes":[0]});
    body["cloud_parent_id"] = json!("root-parent");
    body["wrap_folder_name"] = json!("ReuseWrap");
    let error = create(&f.shared, &body, &cloud, &f.client).unwrap_err();
    assert_eq!(error.0, 502);
    let job = locked(&f.shared, |s| Ok(s.jobs()[0].clone())).unwrap();
    let id = job["job_id"].as_str().unwrap().to_owned();
    assert_eq!(job["status"], "failed");
    assert_eq!(job["cloud_wrap_folder_id"], "dir-wrap");
    assert_eq!(cloud.folder_calls.lock().unwrap().len(), 1);

    cloud.create_fail.store(false, Ordering::SeqCst);
    let (status, payload) = retry(&f.shared, &id, &cloud, "client-test").unwrap();
    assert_eq!(status, 200);
    assert_eq!(payload["job"]["cloud_task_id"], "cloud-d77");
    assert_eq!(
        cloud.folder_calls.lock().unwrap().len(),
        1,
        "retry must reuse folder id"
    );
    assert_eq!(cloud.bodies("v1/create_task")[1]["parentId"], "dir-wrap");
    assert_eq!(cloud.bodies("v1/create_task")[1]["fileIndexes"], json!([0]));
}

#[test]
fn d77_resolve_action_requires_login_and_valid_url() {
    let f = Fixture::new();
    let (status, payload) = execute(
        &f.shared,
        Action::Resolve,
        json!({"url":"magnet:?xt=urn:btih:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}),
        std::collections::HashMap::new(),
        &f.client,
    );
    assert_eq!(status, 502);
    assert_eq!(payload["code"], json!("upstream"));
    assert_eq!(payload["error"], json!(cloud::NOT_LOGGED_IN));

    let (status, payload) = execute(
        &f.shared,
        Action::Resolve,
        json!({"url":"  "}),
        std::collections::HashMap::new(),
        &f.client,
    );
    assert_eq!(status, 400);
    assert_eq!(payload["code"], json!("bad_request"));
    assert_eq!(payload["error"], json!("URL 不能为空"));
}

#[test]
fn d77_wrap_folder_name_must_be_string() {
    let f = Fixture::new();
    let mut body = f.body.clone();
    body["wrap_folder_name"] = json!(123);
    let error = prepare(&body, &f.client).unwrap_err();
    assert_eq!(error.0, 400);
    assert_eq!(error.2, "wrap_folder_name 必须是字符串");
}

#[test]
fn d80_client_scoped_idempotency_never_leaks_or_hijacks_other_client_job() {
    let f = Fixture::new();
    let cloud = Fake::new(&f.shared);
    let other = AuthClient {
        client_id: "client-other".into(),
        client_name: "Other".into(),
        approved_dir: slash(&f.dir),
    };
    let mut body = f.body.clone();
    body["idempotency_key"] = json!("shared-key");
    let (status_a, payload_a) = create(&f.shared, &body, &cloud, &f.client).unwrap();
    assert_eq!(status_a, 201);
    let id_a = payload_a["job"]["job_id"].as_str().unwrap().to_owned();
    let (status_b, payload_b) = create(&f.shared, &body, &cloud, &other).unwrap();
    assert_eq!(status_b, 201, "cross-client explicit key must not dedup");
    assert_ne!(payload_b["job"]["job_id"], payload_a["job"]["job_id"]);
    assert_eq!(payload_b["job"]["status"], "cloud_done");
    assert_eq!(payload_b["deduplicated"], false);
    // Same client/key remains idempotent and returns only its own job.
    let (status_a2, payload_a2) = create(&f.shared, &body, &cloud, &f.client).unwrap();
    assert_eq!(status_a2, 200);
    assert_eq!(payload_a2["job"]["job_id"], id_a);
    assert_eq!(payload_a2["deduplicated"], true);
    // Default deterministic key is also owner-scoped.
    let mut default_body = f.body.clone();
    default_body["target_dir"] = json!(slash(&f.dir));
    let (_, a) = create(&f.shared, &default_body, &cloud, &f.client).unwrap();
    let (_, b) = create(&f.shared, &default_body, &cloud, &other).unwrap();
    assert_ne!(a["job"]["job_id"], b["job"]["job_id"]);
    assert_ne!(a["job"]["idempotency_key"], b["job"]["idempotency_key"]);
}

#[test]
fn d80_revoke_client_stops_live_job_and_blocks_background_refresh() {
    let f = Fixture::new();
    let cloud = Fake::new(&f.shared);
    let mut body = f.body.clone();
    body["auto_download"] = json!(true);
    let (_, payload) = create(&f.shared, &body, &cloud, &f.client).unwrap();
    let id = payload["job"]["job_id"].as_str().unwrap().to_owned();
    assert!(locked(&f.shared, |s| Ok(s.live.contains(&id))).unwrap());
    revoke_client_jobs(&f.shared, "client-test").unwrap();
    let job = locked(&f.shared, |s| s.find(&id)).unwrap();
    assert_eq!(job["status"], "cancelled");
    assert_eq!(job["can_retry"], false);
    assert!(!locked(&f.shared, |s| Ok(s.live.contains(&id))).unwrap());
    // Revoked owner jobs are skipped by refresh/reconcile and cannot be retried.
    refresh(&f.shared, &id).unwrap();
    let other_cloud = Fake::new(&f.shared);
    assert_eq!(
        retry(&f.shared, &id, &other_cloud, "client-test")
            .unwrap_err()
            .0,
        409
    );
    // Reopen with a revoked id: any still-active job is cancelled and un-live.
    let mut restarted = Fixture::open(&f.dir).unwrap();
    restarted.set_revoked_clients(std::collections::HashSet::from(["client-test".to_string()]));
    restarted.enforce_revoked_clients().unwrap();
    assert!(!restarted.active_jobs().contains(&id));
}

#[test]
fn d80_poll_walks_pages_beyond_first_100_cloud_tasks() {
    struct Paged {
        calls: std::cell::RefCell<Vec<u64>>,
    }
    impl Cloud for Paged {
        fn post(&self, endpoint: &str, body: Value) -> std::result::Result<Value, String> {
            assert_eq!(endpoint, "v1/list_task");
            let page = body["page"].as_u64().unwrap();
            self.calls.borrow_mut().push(page);
            if page == 0 {
                let list: Vec<Value> = (0..100)
                    .map(|i| json!({"taskId": format!("old-{i}"), "status": 2}))
                    .collect();
                Ok(json!({"list": list, "total": 150}))
            } else {
                Ok(json!({"list": [{"taskId": "target", "status": 2}], "total": 150}))
            }
        }
    }
    let cloud = Paged {
        calls: std::cell::RefCell::new(Vec::new()),
    };
    let found = cloud::poll(&cloud, "target").expect("later page task");
    assert_eq!(found["taskId"], "target");
    assert_eq!(*cloud.calls.borrow(), vec![0, 1]);
}

#[test]
fn d84_revoked_client_history_does_not_block_store_open() {
    let f = Fixture::new();
    let landing = f.dir.join("gy-old-revoked");
    fs::create_dir_all(&landing).unwrap();
    let jobs = json!({
        "version": 1,
        "jobs": [{
            "job_id": "gy-old-revoked",
            "client_id": "revoked-client",
            "idempotency_key": "old-key",
            "name": "old",
            "status": "downloading",
            "cloud_done": true,
            "target_dir": slash(&f.dir),
            "landing_dir": slash(&landing),
            "delivered_files": [{"file_id": "f1", "file_name": "movie.mp4", "size": 4}],
            "files": [{"file_id": "f1", "file_name": "movie.mp4", "safe_name": "movie.mp4", "size": 4,
                "state": "pending", "path": null, "verified_size": 0}]
        }]
    });
    fs::write(f.dir.join("integration_jobs.json"), jobs.to_string()).unwrap();
    let revoked = std::collections::HashSet::from(["revoked-client".to_string()]);
    let mut store = JobStore::open_with_revoked_clients(
        &f.dir.join("config.json"),
        &json!({"enabled": true, "max_attempts": 3, "stability_seconds": 0}),
        &[],
        &revoked,
    )
    .expect("historical revoked job must not fail store open")
    .unwrap();
    store.enforce_revoked_clients().unwrap();
    let job = store.find("gy-old-revoked").unwrap();
    assert_eq!(job["status"], "cancelled");
    assert_eq!(job["can_retry"], false);
    assert!(store.active_jobs().is_empty());
    assert!(store.roots.is_empty());
}

#[test]
fn d84_legacy_v1314_default_key_still_deduplicates_same_client_only() {
    let f = Fixture::new();
    let cloud = Fake::new(&f.shared);
    let mut old_job = prepare(&f.body, &f.client).unwrap();
    let old_key = legacy_key_pre_client(
        old_job["btih"].as_str().unwrap(),
        &old_job["selection"],
        old_job["target_dir"].as_str().unwrap(),
    );
    old_job["idempotency_key"] = json!(old_key);
    old_job["name"] = json!("legacy-upgrade-job");
    let old_id = old_job["job_id"].as_str().unwrap().to_owned();
    locked(&f.shared, |s| s.save(old_job)).unwrap();

    let (status, payload) = create(&f.shared, &f.body, &cloud, &f.client).unwrap();
    assert_eq!(
        status, 200,
        "same client default request must dedup v1.3.14 key"
    );
    assert_eq!(payload["deduplicated"], true);
    assert_eq!(payload["job"]["job_id"], old_id);
    assert_eq!(payload["job"]["name"], "legacy-upgrade-job");

    // Cross-client isolation remains intact even for the same old formula key.
    let other = AuthClient {
        client_id: "client-other".into(),
        client_name: "Other".into(),
        approved_dir: slash(&f.dir),
    };
    let (status_other, payload_other) = create(&f.shared, &f.body, &cloud, &other).unwrap();
    assert_eq!(status_other, 201);
    assert_eq!(payload_other["deduplicated"], false);
    assert_ne!(payload_other["job"]["job_id"], old_id);
    assert_ne!(
        payload_other["job"]["idempotency_key"],
        payload["job"]["idempotency_key"]
    );
}

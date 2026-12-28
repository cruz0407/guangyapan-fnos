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

        fn list_children(&self, _: &str) -> std::result::Result<Vec<Value>, String> {
            Ok(vec![json!({
                "fileId": "default-parent",
                "fileName": "来自：云添加",
                "resType": 2
            })])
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

    fn list_children(&self, parent: &str) -> std::result::Result<Vec<Value>, String> {
        assert_eq!(parent, "", "default parent lookup must list the cloud root");
        Ok(vec![json!({
            "fileId": "default-parent",
            "fileName": "来自：云添加",
            "resType": 2
        })])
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

    fn list_children(&self, parent: &str) -> std::result::Result<Vec<Value>, String> {
        assert_eq!(parent, "", "default parent lookup must list the cloud root");
        Ok(vec![json!({
            "fileId": "default-parent",
            "fileName": "来自：云添加",
            "resType": 2
        })])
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
    body["wrap_folder_name"] = json!(" a:b*?\"<>| ");
    let (status, payload) = create(&f.shared, &body, &cloud, &f.client).unwrap();
    assert_eq!(status, 201);
    assert_eq!(
        *cloud.folder_calls.lock().unwrap(),
        vec![("a_b_".to_owned(), "parent-root".to_owned())]
    );
    let create_body = &cloud.bodies("v1/create_task")[0];
    assert_eq!(create_body["parentId"], "dir-wrap");
    assert_eq!(create_body["fileIndexes"], json!([0]));
    let id = payload["job"]["job_id"].as_str().unwrap();
    let job = locked(&f.shared, |s| s.find(id)).unwrap();
    assert_eq!(job["wrap_folder_name"], "a_b_");
    assert_eq!(job["cloud_wrap_folder_id"], "dir-wrap");
    assert_eq!(job["landing_dir"], slash(&f.dir.join("a_b_")));
    assert_eq!(payload["job"]["wrap_folder_name"], "a_b_");
    assert_eq!(payload["job"]["landing_dir"], slash(&f.dir.join("a_b_")));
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
        vec![("SingleWrap".to_owned(), "default-parent".to_owned())]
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
fn poll_merges_concurrent_get_and_rechecks_revocation_after_slow_page() {
    struct Slow<'a>(&'a Shared, &'a Value, std::cell::Cell<usize>);
    impl Cloud for Slow<'_> {
        fn post(&self, _: &str, _: Value) -> std::result::Result<Value, String> {
            assert_eq!(self.2.replace(1), 0, "concurrent GET launched another scan");
            poll_pending(
                self.0,
                text(self.1, "job_id").unwrap(),
                "same",
                &self.1["attempts"],
                self,
            )
            .unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20));
            locked(self.0, |s| {
                s.revoked_clients.insert("client-test".into());
                Ok(())
            })
            .unwrap();
            Ok(json!({"list":[{"taskId":"same","status":3}]}))
        }
    }
    let f = Fixture::new();
    let mut job = prepare(&f.body, &f.client).unwrap();
    job["cloud_task_id"] = json!("same");
    let id = text(&job, "job_id").unwrap();
    locked(&f.shared, |s| s.save(job.clone())).unwrap();
    let slow = Slow(&f.shared, &job, Default::default());
    poll_pending(&f.shared, id, "same", &job["attempts"], &slow).unwrap();
    assert_eq!(slow.2.get(), 1);
    assert_eq!(
        locked(&f.shared, |s| s.find(id)).unwrap()["status"],
        "cloud_pending"
    );
}

#[test]
fn pending_legacy_notice_migrates_and_clears_after_a_successful_poll() {
    struct Found;
    impl Cloud for Found {
        fn post(&self, op: &str, _: Value) -> std::result::Result<Value, String> {
            assert_eq!(op, "v1/list_task");
            Ok(json!({"list":[{"taskId":"same","status":1}]}))
        }
    }
    let f = Fixture::new();
    let mut job = prepare(&f.body, &f.client).unwrap();
    job["cloud_task_id"] = json!("same");
    job["last_error"] = json!("云任务查询：上游暂时不可用，稍后重查");
    let id = text(&job, "job_id").unwrap();
    locked(&f.shared, |s| s.save(job.clone())).unwrap();
    let legacy = crate::integration::public_job(&job);
    assert_eq!(legacy["last_error"], "");
    assert_eq!(legacy["poll_notice"], job["last_error"]);
    poll_pending(&f.shared, id, "same", &job["attempts"], &Found).unwrap();
    let refreshed = locked(&f.shared, |s| s.find(id)).unwrap();
    assert_eq!(refreshed["last_error"], "");
    assert_eq!(refreshed["cloud_status"], 1);
    assert!(
        crate::integration::public_job(&refreshed)
            .get("poll_notice")
            .is_none()
    );
}

#[test]
fn initial_disconnect_leaves_one_immediate_refresh_before_backoff() {
    struct Disconnect(std::cell::Cell<usize>);
    impl Cloud for Disconnect {
        fn post(&self, op: &str, _: Value) -> std::result::Result<Value, String> {
            assert_eq!(op, "v1/list_task");
            self.0.set(self.0.get() + 1);
            Err("private detail".into())
        }
    }
    let f = Fixture::new();
    let mut job = prepare(&f.body, &f.client).unwrap();
    job["cloud_task_id"] = json!("same");
    let id = text(&job, "job_id").unwrap();
    locked(&f.shared, |s| s.save(job.clone())).unwrap();
    let cloud = Disconnect(Default::default());
    polling::poll_submitted(&f.shared, id, "same", &job["attempts"], &cloud).unwrap();
    let after = locked(&f.shared, |s| s.find(id)).unwrap();
    assert_eq!(after["last_error"], "");
    let public = crate::integration::public_job(&after);
    assert_eq!(public["last_error"], "");
    assert!(public["poll_notice"].as_str().unwrap().contains("上游"));
    for _ in 0..3 {
        poll_pending(&f.shared, id, "same", &job["attempts"], &cloud).unwrap();
    }
    assert_eq!(cloud.0.get(), 2);
    let after = locked(&f.shared, |s| s.find(id)).unwrap();
    assert_eq!(after["attempts"], job["attempts"]);
    assert_eq!(after["last_error"], "");
    assert!(!after.to_string().contains("private detail"));
}

#[test]
fn missing_window_and_upstream_are_distinct_and_back_off_without_resubmit() {
    struct Missing(&'static str, std::cell::Cell<usize>);
    impl Cloud for Missing {
        fn post(&self, op: &str, _: Value) -> std::result::Result<Value, String> {
            assert_eq!(op, "v1/list_task");
            self.1.set(self.1.get() + 1);
            match self.0 {
                "上游" => Err("private upstream detail".into()),
                "2000" => Ok(json!({"list":vec![json!({"taskId":"other"});100],"total":5000})),
                _ => Ok(json!({"list":[]})),
            }
        }
    }
    for diagnostic in ["上游", "2000", "超过一天"] {
        let f = Fixture::new();
        let mut job = prepare(&f.body, &f.client).unwrap();
        job["cloud_task_id"] = json!("same");
        job["created_at"] = json!(1);
        let id = text(&job, "job_id").unwrap();
        locked(&f.shared, |s| s.save(job.clone())).unwrap();
        let missing = Missing(diagnostic, Default::default());
        for _ in 0..2 {
            poll_pending(&f.shared, id, "same", &job["attempts"], &missing).unwrap();
        }
        assert_eq!(missing.1.get(), if diagnostic == "2000" { 20 } else { 1 });
        let after = locked(&f.shared, |s| s.find(id)).unwrap();
        assert_eq!(after["attempts"], job["attempts"]);
        assert_eq!(after["status"], "cloud_pending");
        assert_eq!(after["last_error"], "");
        assert!(text(&after, "poll_notice").unwrap().contains(diagnostic));
        assert!(!after.to_string().contains("private upstream detail"));
    }
}

#[test]
fn one_scan_per_permission_domain_finds_item_1001() {
    struct Pages(std::cell::RefCell<Vec<u64>>);
    impl Cloud for Pages {
        fn post(&self, endpoint: &str, body: Value) -> std::result::Result<Value, String> {
            assert_eq!(endpoint, "v1/list_task");
            let p = body["page"].as_u64().unwrap();
            self.0.borrow_mut().push(p);
            let list: Vec<_> = (p * 100..((p + 1) * 100).min(1001))
                .map(|i| json!({"taskId":format!("task-{i}"),"status":1}))
                .collect();
            Ok(json!({"list":list,"total":1001}))
        }
    }
    for n in [1, 20, 100] {
        let f = Fixture::new();
        let cloud = Pages(Default::default());
        let mut jobs = Vec::new();
        for i in 0..n {
            let mut job = prepare(&f.body, &f.client).unwrap();
            job["status"] = json!("cloud_pending");
            job["cloud_task_id"] = json!(format!("task-{}", 1000 - i));
            jobs.push(job);
        }
        locked(&f.shared, |s| {
            for job in &jobs {
                s.live.insert(text(job, "job_id")?.to_owned());
            }
            s.data["jobs"] = json!(jobs);
            Ok(())
        })
        .unwrap();
        for j in &jobs {
            poll_pending(
                &f.shared,
                text(j, "job_id").unwrap(),
                text(j, "cloud_task_id").unwrap(),
                &j["attempts"],
                &cloud,
            )
            .unwrap();
        }
        assert_eq!(*cloud.0.borrow(), (0..=10).collect::<Vec<_>>());
        locked(&f.shared, |s| {
            assert!(s.jobs().iter().all(|j| j["cloud_status"] == 1));
            Ok(())
        })
        .unwrap();
    }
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

// ---------------- D86: wrap_folder_name local landing + upgrade compat ----------------

struct D86Cloud {
    resolve: Value,
    folder_calls: std::sync::Mutex<Vec<(String, String)>>,
    calls: std::sync::Mutex<Vec<(String, Value)>>,
    list: Value,
}

impl D86Cloud {
    fn new(resolve: Value) -> Self {
        Self {
            resolve,
            folder_calls: std::sync::Mutex::new(Vec::new()),
            calls: std::sync::Mutex::new(Vec::new()),
            list: json!([]),
        }
    }
    fn with_cloud_task(mut self, file_name: &str, size: u64) -> Self {
        self.list = json!([{
            "taskId": "cloud-wrap", "status": 2, "resType": 1,
            "fileId": "file-wrap", "fileName": file_name, "fileSize": size
        }]);
        self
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

impl Cloud for D86Cloud {
    fn post(&self, endpoint: &str, body: Value) -> std::result::Result<Value, String> {
        self.calls.lock().unwrap().push((endpoint.to_owned(), body));
        match endpoint {
            "v1/resolve_res" => Ok(self.resolve.clone()),
            "v1/create_task" => Ok(json!({"taskId":"cloud-wrap"})),
            "v1/list_task" => Ok(json!({"list": self.list.clone()})),
            "v2/retry_task" => Ok(json!({})),
            _ => Err("unexpected endpoint".into()),
        }
    }
    fn list_children(&self, parent: &str) -> std::result::Result<Vec<Value>, String> {
        assert_eq!(parent, "", "default parent lookup must list the cloud root");
        Ok(vec![json!({
            "fileId": "default-parent",
            "fileName": "来自：云添加",
            "resType": 2
        })])
    }

    fn ensure_folder(&self, name: &str, parent: &str) -> std::result::Result<String, String> {
        self.folder_calls
            .lock()
            .unwrap()
            .push((name.to_owned(), parent.to_owned()));
        Ok("dir-wrap".into())
    }
}

#[tokio::test]
async fn d87_clear_delivery() {
    d87_delivery(false, false, false).await;
    d87_delivery(false, true, false).await;
    d87_delivery(false, true, true).await;
}
#[tokio::test]
async fn d87_pause_delivery() {
    d87_delivery(true, false, false).await;
}
async fn d87_delivery(pause: bool, single: bool, delete: bool) {
    use crate::transfers::{TransferQueue, exec::Scheduler};
    use std::sync::Arc;
    let f = Fixture::new();
    let cloud = D86Cloud::new(d86_one_file_resolve()).with_cloud_task("LAFBD-41.H265", 4);
    let mut body = f.body.clone();
    body["auto_download"] = json!(true);
    body["cloud_parent_id"] = json!("parent-root");
    body["wrap_folder_name"] = json!("LAFBD-41");
    let (_, payload) = create(&f.shared, &body, &cloud, &f.client).unwrap();
    let id = payload["job"]["job_id"].as_str().unwrap();
    let landing = f.dir.join("LAFBD-41");
    fs::create_dir(&landing).unwrap();
    let store = f.dir.join("queue.json");
    let queue = Arc::new(TransferQueue::open(store.clone()));
    let scheduler = Scheduler::unavailable(queue.clone(), 1);
    let task = queue.enqueue("f", "LAFBD-41.H265", landing.to_str().unwrap(), 4);
    scheduler.d87_managed(&task, false);
    assert!(scheduler.pause(&task));
    let attempts = locked(&f.shared, |s| {
        let mut job = s.find(id)?;
        job["status"] = json!("downloading");
        job["files"][0]["transfer_task_id"] = json!(task);
        let attempts = job["attempts"].clone();
        s.save(job)?;
        s.live.insert(id.into());
        s.transfers = Some(scheduler.clone());
        Ok(attempts)
    })
    .unwrap();
    let restart = || {
        let new_queue = Arc::new(TransferQueue::open(store.clone()));
        let scheduler = Scheduler::unavailable(new_queue, 1);
        let restarted = JobStore::open_with_queue(
            &f.dir.join("config.json"),
            &json!({"enabled":true,"stability_seconds":0}),
            std::slice::from_ref(&f.dir),
            &Default::default(),
            Some(scheduler.clone()),
        )
        .unwrap()
        .unwrap();
        assert!(restarted.active_jobs().iter().any(|job| job == id));
        *f.shared.lock().unwrap() = Some(restarted);
        scheduler
    };
    let scheduler = if pause { restart() } else { scheduler };
    if pause {
        refresh(&f.shared, id).unwrap();
        refresh(&f.shared, id).unwrap();
        assert_eq!(scheduler.managed_status(&task).as_deref(), Some("paused"));
        assert!(landing.exists());
        assert_eq!(
            TransferQueue::open(store.clone()).snapshot()[&task]["status"],
            "paused"
        );
        scheduler.d87_reserve_slot();
        assert!(scheduler.resume(&task));
        assert!(scheduler.resume(&task));
        assert_eq!(scheduler.managed_status(&task).as_deref(), Some("pending"));
    }
    scheduler.d87_managed(&task, true);
    if !pause {
        assert_eq!(
            scheduler.remove(single.then_some(task.as_str()), delete)["cleared"],
            1
        );
        assert_eq!(queue.snapshot(), json!({}));
        restart();
    }
    refresh(&f.shared, id).unwrap();
    let job = locked(&f.shared, |s| s.find(id)).unwrap();
    assert!(landing.exists());
    assert_eq!(landing.join("LAFBD-41.H265").exists(), !delete);
    if delete {
        assert_eq!(job["status"], "cancelled");
    } else {
        assert_eq!(job["status"], "local_done");
        assert_eq!(job["attempts"], attempts);
    }
}

fn d86_one_file_resolve() -> Value {
    json!({"btResInfo":{"fileName":"LAFBD-41.H265","subfiles":[
        {"fileIndex":0,"fileName":"LAFBD-41.H265","fileSize":4}
    ],"excludeIndices":[]}})
}

#[test]
fn d86_single_wrap_lands_in_same_named_folder_and_public_view() {
    let f = Fixture::new();
    let cloud = D86Cloud::new(d86_one_file_resolve()).with_cloud_task("LAFBD-41.H265", 4);
    let mut body = f.body.clone();
    body["auto_download"] = json!(true);
    body["cloud_parent_id"] = json!("parent-root");
    body["wrap_folder_name"] = json!("LAFBD-41");
    let (status, payload) = create(&f.shared, &body, &cloud, &f.client).unwrap();
    assert_eq!(status, 201);
    assert_eq!(
        *cloud.folder_calls.lock().unwrap(),
        vec![("LAFBD-41".to_owned(), "parent-root".to_owned())]
    );
    assert_eq!(cloud.bodies("v1/create_task")[0]["parentId"], "dir-wrap");
    assert_eq!(
        payload["job"]["landing_dir"],
        slash(&f.dir.join("LAFBD-41"))
    );
    assert_eq!(payload["job"]["wrap_folder_name"], "LAFBD-41");
    let id = payload["job"]["job_id"].as_str().unwrap().to_owned();
    // Simulate completed local download inside <target>/<wrap>/.
    let landing = f.dir.join("LAFBD-41");
    fs::create_dir(&landing).unwrap();
    fs::write(landing.join("LAFBD-41.H265"), b"data").unwrap();
    let job = locked(&f.shared, |s| Ok(s.get_job(&id)?)).unwrap().unwrap();
    assert_eq!(job["status"], "local_done");
    let expected_file = slash(&landing.join("LAFBD-41.H265"));
    assert_eq!(job["files"][0]["path"], expected_file);
    assert_eq!(job["landing_dir"], slash(&landing));
    assert_eq!(job["wrap_folder_name"], "LAFBD-41");
    assert!(
        job["files"][0]["path"]
            .as_str()
            .unwrap()
            .starts_with(&format!("{}/LAFBD-41/", slash(&f.dir)))
    );
}

#[test]
fn d86_no_wrap_keeps_job_id_landing_and_no_subfile_wrap_uses_wrap_folder() {
    let f = Fixture::new();
    let cloud = D86Cloud::new(d86_one_file_resolve()).with_cloud_task("LAFBD-41.H265", 4);
    let (status, payload) = create(&f.shared, &f.body, &cloud, &f.client).unwrap();
    assert_eq!(status, 201);
    let id = payload["job"]["job_id"].as_str().unwrap();
    assert_eq!(payload["job"]["landing_dir"], slash(&f.dir.join(id)));
    assert_eq!(payload["job"]["wrap_folder_name"], "");

    let f2 = Fixture::new();
    let cloud2 = D86Cloud::new(json!({"btResInfo":{"fileName":"NoSub","subfiles":[]}}));
    let mut body = f2.body.clone();
    body["wrap_folder_name"] = json!("NoSubWrap");
    let (status, payload) = create(&f2.shared, &body, &cloud2, &f2.client).unwrap();
    assert_eq!(status, 201);
    assert_eq!(
        payload["job"]["landing_dir"],
        slash(&f2.dir.join("NoSubWrap"))
    );
    assert!(
        cloud2.bodies("v1/create_task")[0]
            .get("fileIndexes")
            .is_none()
    );
}

#[test]
fn d86_wrap_validation_rejects_empty_traversal_separators_control_and_incomplete() {
    let f = Fixture::new();
    let cloud = D86Cloud::new(d86_one_file_resolve());
    let invalid = [
        json!(""),
        json!("   "),
        json!("..."),
        json!("."),
        json!(".."),
        json!("../evil"),
        json!("a/b"),
        json!("a\\b"),
        json!("a..b"),
        json!("a\r\nb"),
        json!("a\tb"),
        json!("a\0b"),
        json!(".guangyapan-incomplete"),
        json!(".GUANGYAPAN-INCOMPLETE"),
        json!(123),
        json!(null),
    ];
    for (idx, value) in invalid.into_iter().enumerate() {
        let mut body = f.body.clone();
        if value.is_null() {
            // null means no wrap; use a legal magnet to prove it is not rejected.
            body["wrap_folder_name"] = json!(null);
            assert!(
                prepare(&body, &f.client).is_ok(),
                "null wrap must mean absent"
            );
            continue;
        }
        body["wrap_folder_name"] = value.clone();
        let err = prepare(&body, &f.client)
            .err()
            .unwrap_or_else(|| panic!("wrap {value} must be rejected"));
        assert_eq!(err.0, 400, "case {idx}: {}", err.2);
        assert!(err.2.contains("wrap_folder_name"), "case {idx}: {}", err.2);
        let err = create(&f.shared, &body, &cloud, &f.client).unwrap_err();
        assert_eq!(err.0, 400, "case {idx}");
    }
    assert_eq!(cloud.bodies("v1/resolve_res").len(), 0);
    assert!(locked(&f.shared, |s| Ok(s.jobs().is_empty())).unwrap());
}

#[test]
fn d86_wrap_legal_name_unchanged_and_illegal_chars_cleaned_with_120_limit() {
    let f = Fixture::new();
    let mut body = f.body.clone();
    body["wrap_folder_name"] = json!("LAFBD-41");
    assert_eq!(parse_wrap_folder_name(&body).unwrap(), "LAFBD-41");
    body["wrap_folder_name"] = json!("  LAFBD 41  ");
    assert_eq!(parse_wrap_folder_name(&body).unwrap(), "LAFBD 41");
    body["wrap_folder_name"] = json!(" a:b*?\"<>| ");
    let cleaned = parse_wrap_folder_name(&body).unwrap();
    assert!(!cleaned.is_empty());
    assert!(!cleaned.contains([':', '*', '?', '"', '<', '>', '|']));
    let long = "x".repeat(130);
    body["wrap_folder_name"] = json!(long);
    let truncated = parse_wrap_folder_name(&body).unwrap();
    assert_eq!(truncated.chars().count(), 120);
}

#[test]
fn d86_wrap_conflicts_reject_other_job_existing_dir_file_and_symlink() {
    let f = Fixture::new();
    let cloud = D86Cloud::new(d86_one_file_resolve());
    let mut body = f.body.clone();
    body["auto_download"] = json!(false);
    body["wrap_folder_name"] = json!("WrapBusy");
    let (status, _) = create(&f.shared, &body, &cloud, &f.client).unwrap();
    assert_eq!(status, 201);
    // Same visible folder from another job is reserved -> 409 before cloud work.
    let mut second = body.clone();
    second["magnet"] = json!(format!("magnet:?xt=urn:btih:{}", "B".repeat(40)));
    let resolve_before = cloud.bodies("v1/resolve_res").len();
    let err = create(&f.shared, &second, &cloud, &f.client).unwrap_err();
    assert_eq!(err.0, 409);
    assert!(
        err.2.contains("占用") || err.2.contains("已存在"),
        "{}",
        err.2
    );
    assert_eq!(cloud.bodies("v1/resolve_res").len(), resolve_before);

    // Existing empty directory is deliberately not reused: explicit 409 rule.
    let f2 = Fixture::new();
    fs::create_dir(f2.dir.join("ExistingDir")).unwrap();
    let mut b2 = f2.body.clone();
    b2["wrap_folder_name"] = json!("ExistingDir");
    let err = create(&f2.shared, &b2, &cloud, &f2.client).unwrap_err();
    assert_eq!(err.0, 409);
    assert!(err.2.contains("已存在"), "{}", err.2);

    // Non-directory at target path -> 409.
    fs::write(f2.dir.join("ExistingFile"), b"x").unwrap();
    b2["wrap_folder_name"] = json!("ExistingFile");
    let err = create(&f2.shared, &b2, &cloud, &f2.client).unwrap_err();
    assert_eq!(err.0, 409);
    assert!(err.2.contains("不是目录"), "{}", err.2);
}

#[cfg(unix)]
#[test]
fn d86_wrap_symlink_target_is_rejected() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let outside = f.dir.join("outside");
    fs::create_dir(&outside).unwrap();
    symlink(&outside, f.dir.join("LinkWrap")).unwrap();
    let cloud = D86Cloud::new(d86_one_file_resolve());
    let mut body = f.body.clone();
    body["wrap_folder_name"] = json!("LinkWrap");
    let err = create(&f.shared, &body, &cloud, &f.client).unwrap_err();
    assert_eq!(err.0, 403);
    assert!(err.2.contains("符号链接"), "{}", err.2);
}

#[test]
fn d86_wrap_cancel_quarantine_and_new_job_after_cancel() {
    let f = Fixture::new();
    let cloud = D86Cloud::new(d86_one_file_resolve()).with_cloud_task("LAFBD-41.H265", 4);
    let mut body = f.body.clone();
    body["auto_download"] = json!(true);
    body["wrap_folder_name"] = json!("CancelWrap");
    let (status, payload) = create(&f.shared, &body, &cloud, &f.client).unwrap();
    assert_eq!(status, 201);
    let id = payload["job"]["job_id"].as_str().unwrap().to_owned();
    let landing = f.dir.join("CancelWrap");
    fs::create_dir(&landing).unwrap();
    fs::write(landing.join("partial.bin"), b"partial").unwrap();
    let view = locked(&f.shared, |s| cancel(s, &id, "client-test"))
        .unwrap()
        .1;
    assert_eq!(view["job"]["status"], "cancelled");
    assert_eq!(view["job"]["landing_dir"], slash(&landing));
    assert_eq!(view["job"]["wrap_folder_name"], "CancelWrap");
    let quarantine = view["job"]["quarantine_dir"].as_str().unwrap();
    assert!(
        quarantine.contains(".guangyapan-incomplete"),
        "{quarantine}"
    );
    assert!(Path::new(quarantine).is_dir());
    assert!(Path::new(quarantine).join("partial.bin").is_file());
    assert!(!landing.exists(), "quarantined wrap landing must move away");

    // A new job may reuse the visible name only after the old job was cancelled
    // and its landing moved out; it must never share the old quarantine folder.
    let cloud2 = D86Cloud::new(d86_one_file_resolve());
    let mut next = f.body.clone();
    next["magnet"] = json!(format!("magnet:?xt=urn:btih:{}", "C".repeat(40)));
    next["auto_download"] = json!(false);
    next["wrap_folder_name"] = json!("CancelWrap");
    let (status, payload2) = create(&f.shared, &next, &cloud2, &f.client).unwrap();
    assert_eq!(status, 201);
    assert_ne!(payload2["job"]["job_id"], id);
    assert_eq!(
        payload2["job"]["landing_dir"],
        slash(&f.dir.join("CancelWrap"))
    );
}

#[test]
fn d86_wrap_failed_retry_reuses_landing_name_and_cloud_folder_id() {
    let f = Fixture::new();
    let cloud = D77Cloud::new(d77_resolve_three());
    cloud
        .create_fail
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut body = f.body.clone();
    body["selection"] = json!({"file_indexes":[0]});
    body["cloud_parent_id"] = json!("root-parent");
    body["wrap_folder_name"] = json!("RetryWrap");
    let err = create(&f.shared, &body, &cloud, &f.client).unwrap_err();
    assert_eq!(err.0, 502);
    let job = locked(&f.shared, |s| Ok(s.jobs()[0].clone())).unwrap();
    let id = job["job_id"].as_str().unwrap().to_owned();
    assert_eq!(job["status"], "failed");
    assert_eq!(job["landing_dir"], slash(&f.dir.join("RetryWrap")));
    assert_eq!(job["cloud_wrap_folder_id"], "dir-wrap");
    assert_eq!(job["wrap_folder_name"], "RetryWrap");

    cloud
        .create_fail
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let (status, payload) = retry(&f.shared, &id, &cloud, "client-test").unwrap();
    assert_eq!(status, 200);
    assert_eq!(
        payload["job"]["landing_dir"],
        slash(&f.dir.join("RetryWrap"))
    );
    assert_eq!(payload["job"]["wrap_folder_name"], "RetryWrap");
    let stored = locked(&f.shared, |s| s.find(&id)).unwrap();
    assert_eq!(stored["cloud_wrap_folder_id"], "dir-wrap");
    assert_eq!(cloud.bodies("v1/create_task")[1]["parentId"], "dir-wrap");
    assert_eq!(cloud.folder_calls.lock().unwrap().len(), 1);
}

#[test]
fn d86_wrap_idempotency_same_client_wrap_diff_wrap_and_old_keys() {
    let f = Fixture::new();
    let cloud = D86Cloud::new(d77_resolve_three());
    let mut body = f.body.clone();
    body["selection"] = json!({"file_indexes":[0]});
    body["wrap_folder_name"] = json!("WrapA");
    let (status, first) = create(&f.shared, &body, &cloud, &f.client).unwrap();
    assert_eq!(status, 201);
    let id_a = first["job"]["job_id"].as_str().unwrap().to_owned();
    let key_a = first["job"]["idempotency_key"].as_str().unwrap().to_owned();
    assert!(
        key_a
            != legacy_key(
                "client-test",
                &"A".repeat(40),
                &json!({"file_indexes":[0],"file_names":[]}),
                &slash(&f.dir)
            )
    );

    // Same client + same magnet/selection/target/wrap dedups.
    let (status, again) = create(&f.shared, &body, &cloud, &f.client).unwrap();
    assert_eq!(status, 200);
    assert_eq!(again["deduplicated"], true);
    assert_eq!(again["job"]["job_id"], id_a);

    // Different wrap name must not dedup; lands in its own folder.
    let mut other_wrap = body.clone();
    other_wrap["magnet"] = json!(format!("magnet:?xt=urn:btih:{}", "D".repeat(40)));
    other_wrap["wrap_folder_name"] = json!("WrapB");
    let (status, b) = create(&f.shared, &other_wrap, &cloud, &f.client).unwrap();
    assert_eq!(status, 201);
    assert_ne!(b["job"]["idempotency_key"], key_a);
    assert_eq!(b["job"]["landing_dir"], slash(&f.dir.join("WrapB")));

    // Upgrade compatibility: a v1.3.15 job with wrap saved under the no-wrap
    // legacy key still dedups only for the same wrap, never a different wrap.
    let f2 = Fixture::new();
    let cloud2 = D77Cloud::new(d77_resolve_three());
    let mut legacy = prepare(&f2.body, &f2.client).unwrap();
    let legacy_sel = json!({"file_indexes":[0],"file_names":[]});
    legacy["selection"] = legacy_sel.clone();
    legacy["wrap_folder_name"] = json!("OldWrap");
    legacy["landing_dir"] = json!(slash(&f2.dir.join("OldWrap")));
    legacy["idempotency_key"] = json!(legacy_key(
        "client-test",
        &"A".repeat(40),
        &legacy_sel,
        &slash(&f2.dir)
    ));
    let old_id = legacy["job_id"].as_str().unwrap().to_owned();
    locked(&f2.shared, |s| s.save(legacy.clone())).unwrap();
    let mut same = f2.body.clone();
    same["selection"] = legacy_sel.clone();
    same["wrap_folder_name"] = json!("OldWrap");
    let (status, dedup) = create(&f2.shared, &same, &cloud2, &f2.client).unwrap();
    assert_eq!(status, 200);
    assert_eq!(dedup["job"]["job_id"], old_id);
    let mut no_wrap = same.clone();
    no_wrap.as_object_mut().unwrap().remove("wrap_folder_name");
    let (status, no_wrap_job) = create(&f2.shared, &no_wrap, &cloud2, &f2.client).unwrap();
    assert_eq!(status, 201);
    assert_ne!(no_wrap_job["job"]["job_id"], old_id);
    let mut diff_wrap = same.clone();
    diff_wrap["magnet"] = json!(format!("magnet:?xt=urn:btih:{}", "E".repeat(40)));
    diff_wrap["wrap_folder_name"] = json!("DifferentWrap");
    let (status, diff_job) = create(&f2.shared, &diff_wrap, &cloud2, &f2.client).unwrap();
    assert_eq!(status, 201);
    assert_ne!(
        diff_job["job"]["idempotency_key"],
        legacy["idempotency_key"]
    );

    // Cross-client isolation for default wrap keys.
    let other = AuthClient {
        client_id: "client-other".into(),
        client_name: "Other".into(),
        approved_dir: slash(&f.dir),
    };
    let other_root = f.dir.join("other-root");
    fs::create_dir(&other_root).unwrap();
    let other = AuthClient {
        approved_dir: slash(&other_root),
        ..other
    };
    let mut cross = body.clone();
    cross["magnet"] = json!(format!("magnet:?xt=urn:btih:{}", "F".repeat(40)));
    cross["target_dir"] = json!(slash(&other_root));
    let (status, cross_job) = create(&f.shared, &cross, &cloud, &other).unwrap();
    assert_eq!(status, 201);
    assert_ne!(cross_job["job"]["job_id"], id_a);
    assert_ne!(cross_job["job"]["idempotency_key"], key_a);
    assert_eq!(
        cross_job["job"]["landing_dir"],
        slash(&other_root.join("WrapA"))
    );
}

#[test]
fn d86_wrap_local_failure_quarantines_then_retry_restores_and_completes() {
    let f = Fixture::new();
    let cloud = D86Cloud::new(d86_one_file_resolve()).with_cloud_task("LAFBD-41.H265", 4);
    let mut body = f.body.clone();
    body["auto_download"] = json!(true);
    body["wrap_folder_name"] = json!("LocalFailWrap");
    let (status, payload) = create(&f.shared, &body, &cloud, &f.client).unwrap();
    assert_eq!(status, 201);
    let id = payload["job"]["job_id"].as_str().unwrap().to_owned();
    let landing = f.dir.join("LocalFailWrap");
    fs::create_dir(&landing).unwrap();
    fs::write(landing.join("LAFBD-41.H265"), b"part").unwrap();
    // Simulate a local download failure: quarantine only this job's directory.
    let failed = locked(&f.shared, |s| {
        let job = s.find(&id)?;
        finish(s, job, true)
    })
    .unwrap()
    .1;
    assert_eq!(failed["job"]["status"], "failed");
    let quarantine = failed["job"]["quarantine_dir"].as_str().unwrap();
    assert!(
        quarantine.contains(".guangyapan-incomplete"),
        "{quarantine}"
    );
    assert!(Path::new(quarantine).join("LAFBD-41.H265").is_file());
    assert!(!landing.exists());

    let (status, retried) = retry(&f.shared, &id, &cloud, "client-test").unwrap();
    assert_eq!(status, 200);
    assert_eq!(retried["job"]["landing_dir"], slash(&landing));
    assert_eq!(retried["job"]["wrap_folder_name"], "LocalFailWrap");
    assert_eq!(retried["job"]["quarantine_dir"], "");
    let stored = locked(&f.shared, |s| s.find(&id)).unwrap();
    assert_eq!(stored["quarantine_dir"], "");
    assert_eq!(stored["landing_dir"], slash(&landing));

    // Retry restores <target>/<wrap>/ and completes with paths inside it.
    fs::create_dir(&landing).unwrap();
    fs::write(landing.join("LAFBD-41.H265"), b"data").unwrap();
    let done = locked(&f.shared, |s| Ok(s.get_job(&id)?)).unwrap().unwrap();
    assert_eq!(done["status"], "local_done");
    assert_eq!(
        done["files"][0]["path"],
        slash(&landing.join("LAFBD-41.H265"))
    );
}

#[test]
fn d86_wrap_public_job_and_legacy_landing_recover() {
    // Existing v1.3.15 wrap job with <target>/<job_id> remains recoverable.
    let f = Fixture::new();
    let landing = f.dir.join("gy-legacy-wrap");
    fs::create_dir(&landing).unwrap();
    fs::write(landing.join("movie.mp4"), b"0123456789").unwrap();
    let mut job = prepare(&f.body, &f.client).unwrap();
    let id = job["job_id"].as_str().unwrap().to_owned();
    job["job_id"] = json!("gy-legacy-wrap");
    job["landing_dir"] = json!(slash(&landing));
    job["wrap_folder_name"] = json!("LegacyWrap");
    job["auto_download"] = json!(true);
    job["cloud_done"] = json!(true);
    job["status"] = json!("cloud_done");
    job["delivered_files"] = json!([{"file_id":"f1","file_name":"movie.mp4","size":10}]);
    job["files"] = json!([]);
    locked(&f.shared, |s| s.save(job)).unwrap();
    let view = locked(&f.shared, |s| Ok(s.get_job("gy-legacy-wrap")?))
        .unwrap()
        .unwrap();
    assert_eq!(view["status"], "local_done");
    assert_eq!(view["landing_dir"], slash(&landing));
    assert_eq!(view["wrap_folder_name"], "LegacyWrap");
    assert_eq!(view["files"][0]["path"], slash(&landing.join("movie.mp4")));
    let _ = id;
}

// ---------------- D267: default cloud parent folder (来自：云添加) ----------------

struct DefaultParentCloud {
    resolve: Value,
    root: std::sync::Mutex<Vec<Value>>,
    list_fail: std::sync::atomic::AtomicBool,
    create_fail: std::sync::atomic::AtomicBool,
    create_empty: std::sync::atomic::AtomicBool,
    wrap_fail: std::sync::atomic::AtomicBool,
    task_fail: std::sync::atomic::AtomicBool,
    list_calls: std::sync::Mutex<Vec<String>>,
    folder_calls: std::sync::Mutex<Vec<(String, String)>>,
    calls: std::sync::Mutex<Vec<(String, Value)>>,
}

impl DefaultParentCloud {
    fn new(resolve: Value, root: Vec<Value>) -> Self {
        Self {
            resolve,
            root: std::sync::Mutex::new(root),
            list_fail: std::sync::atomic::AtomicBool::new(false),
            create_fail: std::sync::atomic::AtomicBool::new(false),
            create_empty: std::sync::atomic::AtomicBool::new(false),
            wrap_fail: std::sync::atomic::AtomicBool::new(false),
            task_fail: std::sync::atomic::AtomicBool::new(false),
            list_calls: std::sync::Mutex::new(Vec::new()),
            folder_calls: std::sync::Mutex::new(Vec::new()),
            calls: std::sync::Mutex::new(Vec::new()),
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

impl Cloud for DefaultParentCloud {
    fn post(&self, endpoint: &str, body: Value) -> std::result::Result<Value, String> {
        self.calls.lock().unwrap().push((endpoint.to_owned(), body));
        match endpoint {
            "v1/resolve_res" => Ok(self.resolve.clone()),
            "v1/create_task" => {
                if self.task_fail.load(Ordering::SeqCst) {
                    Err("quota exceeded token SECRET".into())
                } else {
                    Ok(json!({"taskId":"cloud-d267"}))
                }
            }
            "v1/list_task" => Ok(json!({"list":[{
                "taskId":"cloud-d267","status":2,"fileId":"file-d267",
                "fileName":"D267.mp4","fileSize":8,"resType":1
            }],"total":1})),
            "v2/retry_task" => Ok(json!({})),
            _ => Err("unexpected endpoint".into()),
        }
    }

    fn list_children(&self, parent: &str) -> std::result::Result<Vec<Value>, String> {
        self.list_calls.lock().unwrap().push(parent.to_owned());
        if self.list_fail.load(Ordering::SeqCst) {
            return Err("list failed token SECRET".into());
        }
        Ok(self.root.lock().unwrap().clone())
    }

    fn ensure_folder(&self, name: &str, parent: &str) -> std::result::Result<String, String> {
        self.folder_calls
            .lock()
            .unwrap()
            .push((name.to_owned(), parent.to_owned()));
        let is_default = name == cloud::DEFAULT_PARENT_NAME;
        if is_default && self.create_fail.load(Ordering::SeqCst) {
            return Err("network failed token SECRET".into());
        }
        if is_default && self.create_empty.load(Ordering::SeqCst) {
            return Ok("   ".into());
        }
        if !is_default && self.wrap_fail.load(Ordering::SeqCst) {
            return Err("wrap failed token SECRET".into());
        }
        let id = if is_default {
            "dir-default"
        } else {
            "dir-wrap"
        };
        if parent.is_empty() {
            self.root.lock().unwrap().push(json!({
                "fileId": id,
                "fileName": name,
                "resType": 2
            }));
        }
        Ok(id.into())
    }
}

fn d267_one_file_resolve() -> Value {
    json!({"btResInfo":{"fileName":"D267","subfiles":[
        {"fileIndex":0,"fileName":"D267.mp4","fileSize":8}
    ],"excludeIndices":[]}})
}

#[test]
fn d267_empty_parent_reuses_existing_variant_folder_without_wrap() {
    let f = Fixture::new();
    let cloud = DefaultParentCloud::new(
        d267_one_file_resolve(),
        vec![
            json!({"fileId":"file-match","fileName":"来自：云添加","resType":1}),
            json!({"fileId":"dir-match","fileName":"来自: 云添加","resType":2}),
            json!({"fileId":"dir-other","fileName":"Other","resType":2}),
        ],
    );
    let (status, _) = create(&f.shared, &f.body, &cloud, &f.client).unwrap();
    assert_eq!(status, 201);
    assert_eq!(*cloud.list_calls.lock().unwrap(), vec![String::new()]);
    assert!(
        cloud.folder_calls.lock().unwrap().is_empty(),
        "existing default folder must be reused, not recreated"
    );
    assert_eq!(cloud.bodies("v1/create_task")[0]["parentId"], "dir-match");
    let id = locked(&f.shared, |s| {
        Ok(s.jobs()[0]["job_id"].as_str().unwrap().to_owned())
    })
    .unwrap();
    let job = locked(&f.shared, |s| s.find(&id)).unwrap();
    assert_eq!(job["cloud_parent_id"], "dir-match");
    assert_eq!(job["cloud_wrap_folder_id"], "");
}

#[test]
fn d267_missing_default_parent_is_created_and_wrap_folder_below_it() {
    let f = Fixture::new();
    let cloud = DefaultParentCloud::new(d267_one_file_resolve(), vec![]);
    let mut body = f.body.clone();
    body["selection"] = json!({"file_indexes":[0]});
    body["wrap_folder_name"] = json!("WrapD267");
    let (status, payload) = create(&f.shared, &body, &cloud, &f.client).unwrap();
    assert_eq!(status, 201);
    assert_eq!(*cloud.list_calls.lock().unwrap(), vec![String::new()]);
    assert_eq!(
        *cloud.folder_calls.lock().unwrap(),
        vec![
            (cloud::DEFAULT_PARENT_NAME.to_owned(), String::new()),
            ("WrapD267".to_owned(), "dir-default".to_owned())
        ]
    );
    let create_body = &cloud.bodies("v1/create_task")[0];
    assert_eq!(create_body["parentId"], "dir-wrap");
    assert_eq!(create_body["fileIndexes"], json!([0]));
    let id = payload["job"]["job_id"].as_str().unwrap();
    let job = locked(&f.shared, |s| s.find(id)).unwrap();
    assert_eq!(job["cloud_parent_id"], "dir-default");
    assert_eq!(job["cloud_wrap_folder_id"], "dir-wrap");
    assert_eq!(job["wrap_folder_name"], "WrapD267");
    assert_eq!(job["landing_dir"], slash(&f.dir.join("WrapD267")));
}

#[test]
fn d267_explicit_parent_takes_priority_and_skips_default_lookup() {
    let f = Fixture::new();
    let cloud = DefaultParentCloud::new(
        d267_one_file_resolve(),
        vec![json!({"fileId":"existing-default","fileName":"来自：云添加","resType":2})],
    );
    let mut plain = f.body.clone();
    plain["cloud_parent_id"] = json!("explicit-parent");
    let (status, _) = create(&f.shared, &plain, &cloud, &f.client).unwrap();
    assert_eq!(status, 201);
    assert!(cloud.list_calls.lock().unwrap().is_empty());
    assert!(cloud.folder_calls.lock().unwrap().is_empty());
    assert_eq!(
        cloud.bodies("v1/create_task")[0]["parentId"],
        "explicit-parent"
    );

    let mut wrapped = f.body.clone();
    wrapped["magnet"] = json!(format!("magnet:?xt=urn:btih:{}", "B".repeat(40)));
    wrapped["selection"] = json!({"file_indexes":[0]});
    wrapped["cloud_parent_id"] = json!("explicit-parent");
    wrapped["wrap_folder_name"] = json!("ExplicitWrap");
    let (status, _) = create(&f.shared, &wrapped, &cloud, &f.client).unwrap();
    assert_eq!(status, 201);
    assert!(cloud.list_calls.lock().unwrap().is_empty());
    assert_eq!(
        *cloud.folder_calls.lock().unwrap(),
        vec![("ExplicitWrap".to_owned(), "explicit-parent".to_owned())]
    );
    assert_eq!(cloud.bodies("v1/create_task")[1]["parentId"], "dir-wrap");
}

#[test]
fn d267_default_parent_failures_are_safe_upstream_errors_without_root_fallback() {
    // Listing failure: sanitized 502, no create_task, job retryable; once the
    // cloud recovers a retry resolves and persists the real parent.
    let f = Fixture::new();
    let cloud = DefaultParentCloud::new(d267_one_file_resolve(), vec![]);
    cloud.list_fail.store(true, Ordering::SeqCst);
    let error = create(&f.shared, &f.body, &cloud, &f.client).unwrap_err();
    assert_eq!(error.0, 502);
    assert_eq!(error.1, "upstream");
    assert!(error.2.contains("解析默认云文件夹失败"), "{}", error.2);
    assert!(!error.2.contains("SECRET"), "{}", error.2);
    assert!(cloud.bodies("v1/create_task").is_empty());
    assert!(cloud.folder_calls.lock().unwrap().is_empty());
    let id = locked(&f.shared, |s| {
        Ok(s.jobs()[0]["job_id"].as_str().unwrap().to_owned())
    })
    .unwrap();
    let failed = locked(&f.shared, |s| s.find(&id)).unwrap();
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["can_retry"], true);
    assert_eq!(failed["cloud_parent_id"], "");
    assert_eq!(failed["attempts"], 0);

    cloud.list_fail.store(false, Ordering::SeqCst);
    let (status, payload) = retry(&f.shared, &id, &cloud, "client-test").unwrap();
    assert_eq!(status, 200);
    assert_eq!(payload["job"]["status"], "cloud_done");
    assert_eq!(cloud.bodies("v1/create_task")[0]["parentId"], "dir-default");
    let recovered = locked(&f.shared, |s| s.find(&id)).unwrap();
    assert_eq!(recovered["cloud_parent_id"], "dir-default");

    // Default folder creation failure.
    let f2 = Fixture::new();
    let cloud2 = DefaultParentCloud::new(d267_one_file_resolve(), vec![]);
    cloud2.create_fail.store(true, Ordering::SeqCst);
    let error = create(&f2.shared, &f2.body, &cloud2, &f2.client).unwrap_err();
    assert_eq!(error.0, 502);
    assert!(error.2.contains("创建默认云文件夹失败"), "{}", error.2);
    assert!(!error.2.contains("SECRET"), "{}", error.2);
    assert!(cloud2.bodies("v1/create_task").is_empty());
    let job = locked(&f2.shared, |s| Ok(s.jobs()[0].clone())).unwrap();
    assert_eq!(job["status"], "failed");
    assert_eq!(job["can_retry"], true);
    assert_eq!(job["cloud_parent_id"], "");

    // Empty folder id from creation is also an explicit error, never "" parent.
    let f3 = Fixture::new();
    let cloud3 = DefaultParentCloud::new(d267_one_file_resolve(), vec![]);
    cloud3.create_empty.store(true, Ordering::SeqCst);
    let error = create(&f3.shared, &f3.body, &cloud3, &f3.client).unwrap_err();
    assert_eq!(error.0, 502);
    assert!(
        error.2.contains("创建默认云文件夹失败：未返回文件夹ID"),
        "{}",
        error.2
    );
    assert!(cloud3.bodies("v1/create_task").is_empty());
    let job = locked(&f3.shared, |s| Ok(s.jobs()[0].clone())).unwrap();
    assert_eq!(job["cloud_parent_id"], "");
}

#[test]
fn d267_retry_after_restart_reuses_persisted_default_parent() {
    let f = Fixture::new();
    let cloud = DefaultParentCloud::new(
        d267_one_file_resolve(),
        vec![json!({"fileId":"dir-existing","fileName":"来自：云添加","resType":2})],
    );
    cloud.task_fail.store(true, Ordering::SeqCst);
    let error = create(&f.shared, &f.body, &cloud, &f.client).unwrap_err();
    assert_eq!(error.0, 502);
    assert!(!error.2.contains("SECRET"), "{}", error.2);
    let id = locked(&f.shared, |s| {
        Ok(s.jobs()[0]["job_id"].as_str().unwrap().to_owned())
    })
    .unwrap();
    let job = locked(&f.shared, |s| s.find(&id)).unwrap();
    assert_eq!(job["status"], "failed");
    assert_eq!(job["cloud_parent_id"], "dir-existing");
    assert_eq!(*cloud.list_calls.lock().unwrap(), vec![String::new()]);

    cloud.task_fail.store(false, Ordering::SeqCst);
    let restarted = Mutex::new(Fixture::open(&f.dir));
    let (status, payload) = retry(&restarted, &id, &cloud, "client-test").unwrap();
    assert_eq!(status, 200);
    assert_eq!(payload["job"]["status"], "cloud_done");
    assert_eq!(
        *cloud.list_calls.lock().unwrap(),
        vec![String::new()],
        "retry must reuse the persisted parent instead of listing the root again"
    );
    assert!(cloud.folder_calls.lock().unwrap().is_empty());
    assert_eq!(
        cloud.bodies("v1/create_task")[1]["parentId"],
        "dir-existing"
    );
    let stored = locked(&restarted, |s| s.find(&id)).unwrap();
    assert_eq!(stored["cloud_parent_id"], "dir-existing");
}

#[test]
fn d267_created_default_parent_persists_when_wrap_fails_and_retry_reuses_it() {
    let f = Fixture::new();
    let cloud = DefaultParentCloud::new(d267_one_file_resolve(), vec![]);
    cloud.wrap_fail.store(true, Ordering::SeqCst);
    let mut body = f.body.clone();
    body["selection"] = json!({"file_indexes":[0]});
    body["wrap_folder_name"] = json!("RetryWrapD267");
    let error = create(&f.shared, &body, &cloud, &f.client).unwrap_err();
    assert_eq!(error.0, 502);
    assert!(error.2.contains("创建同名文件夹失败"), "{}", error.2);
    assert!(!error.2.contains("SECRET"), "{}", error.2);
    assert!(cloud.bodies("v1/create_task").is_empty());
    let id = locked(&f.shared, |s| {
        Ok(s.jobs()[0]["job_id"].as_str().unwrap().to_owned())
    })
    .unwrap();
    let job = locked(&f.shared, |s| s.find(&id)).unwrap();
    assert_eq!(job["status"], "failed");
    assert_eq!(job["cloud_parent_id"], "dir-default");
    assert_eq!(job["cloud_wrap_folder_id"], "");
    assert_eq!(
        *cloud.folder_calls.lock().unwrap(),
        vec![
            (cloud::DEFAULT_PARENT_NAME.to_owned(), String::new()),
            ("RetryWrapD267".to_owned(), "dir-default".to_owned())
        ]
    );

    cloud.wrap_fail.store(false, Ordering::SeqCst);
    let restarted = Mutex::new(Fixture::open(&f.dir));
    let (status, payload) = retry(&restarted, &id, &cloud, "client-test").unwrap();
    assert_eq!(status, 200);
    assert_eq!(payload["job"]["status"], "cloud_done");
    assert_eq!(
        *cloud.list_calls.lock().unwrap(),
        vec![String::new()],
        "already-resolved default parent must not be looked up again"
    );
    assert_eq!(
        *cloud.folder_calls.lock().unwrap(),
        vec![
            (cloud::DEFAULT_PARENT_NAME.to_owned(), String::new()),
            ("RetryWrapD267".to_owned(), "dir-default".to_owned()),
            ("RetryWrapD267".to_owned(), "dir-default".to_owned())
        ],
        "the default folder is created once; only the failed wrap folder is retried"
    );
    assert_eq!(cloud.bodies("v1/create_task")[0]["parentId"], "dir-wrap");
    let stored = locked(&restarted, |s| s.find(&id)).unwrap();
    assert_eq!(stored["cloud_parent_id"], "dir-default");
    assert_eq!(stored["cloud_wrap_folder_id"], "dir-wrap");
}

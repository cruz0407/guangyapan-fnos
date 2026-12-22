use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use axum::http::HeaderMap;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::*;

#[derive(Debug)]
struct HttpResponse {
    status: u16,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

impl HttpResponse {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
}

fn test_auth() -> AdminAuth {
    AdminAuth::new(
        |headers: &HeaderMap, query: Option<&HashMap<String, String>>| {
            let header_token = headers
                .get("x-web-session")
                .and_then(|value| value.to_str().ok())
                .map(str::trim)
                .filter(|token| !token.is_empty())
                .map(str::to_string);
            let cookie_token = headers
                .get("cookie")
                .and_then(|value| value.to_str().ok())
                .and_then(|text| {
                    text.split(';').find_map(|part| {
                        let (name, value) = part.trim().split_once('=')?;
                        (name.trim() == "gyp_web_session")
                            .then(|| value.trim().trim_matches('"').to_string())
                    })
                })
                .filter(|token| !token.is_empty());
            let query_token = query
                .and_then(|params| params.get("web_session"))
                .map(|token| token.trim().to_string())
                .filter(|token| !token.is_empty());
            let token = header_token
                .or(cookie_token)
                .or(query_token)
                .unwrap_or_default();
            token == "test-session-token"
        },
    )
}

fn state(logs: LogStore, download_dir: &str, roots: FsRoots) -> Arc<LocalAdmin> {
    Arc::new(LocalAdmin::new(
        test_auth(),
        logs,
        FsState::new(roots, download_dir),
    ))
}

async fn spawn(state: Arc<LocalAdmin>) -> SocketAddr {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, routes(state)).await;
    });
    addr
}

async fn request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> HttpResponse {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let payload = body.unwrap_or("");
    let mut raw = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    for (name, value) in headers {
        raw.push_str(&format!("{name}: {value}\r\n"));
    }
    if body.is_some() {
        raw.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            payload.len()
        ));
    }
    raw.push_str("\r\n");
    raw.push_str(payload);
    stream.write_all(raw.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.unwrap();
    let split = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("HTTP response must contain header separator");
    let head = String::from_utf8_lossy(&response[..split]).to_string();
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    let mut parsed_headers = HashMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            parsed_headers.insert(name.trim().to_lowercase(), value.trim().to_string());
        }
    }
    let body = response[split + 4..].to_vec();
    HttpResponse {
        status,
        headers: parsed_headers,
        body,
    }
}

fn auth_headers() -> [(&'static str, &'static str); 1] {
    [("X-Web-Session", "test-session-token")]
}

#[tokio::test]
async fn unauthorized_all_management_endpoints_use_legacy_error_and_auth_forms_work() {
    let dir = TempDir::new().unwrap();
    let logs = LogStore::new();
    let fs = FsState::new(FsRoots::synthetic(vec![], vec![]), "");
    let addr = spawn(Arc::new(LocalAdmin::new(test_auth(), logs, fs))).await;
    let target = dir.path().to_string_lossy().replace('\\', "/");
    let mkdir_path = format!("{target}/denied");

    let cases: Vec<(&str, String, Option<String>)> = vec![
        ("GET", "/api/logs".to_string(), None),
        ("GET", "/api/logs/export".to_string(), None),
        ("POST", "/api/logs/clear".to_string(), None),
        (
            "POST",
            "/api/logs/report".to_string(),
            Some("{}".to_string()),
        ),
        ("GET", format!("/api/fs/browse?path={target}"), None),
        (
            "GET",
            format!("/api/fs/check-file?targetDir={target}&fileName=x"),
            None,
        ),
        (
            "POST",
            "/api/fs/mkdir".to_string(),
            Some(format!("{{\"path\":\"{mkdir_path}\"}}")),
        ),
    ];
    for (method, path, body) in &cases {
        let response = request(addr, method, path, &[], body.as_deref()).await;
        assert_eq!(response.status, 401, "{method} {path}");
        assert_eq!(
            response.headers.get("content-type").map(String::as_str),
            Some("application/json; charset=utf-8")
        );
        assert_eq!(
            response.headers.get("cache-control").map(String::as_str),
            Some("no-store")
        );
        assert_eq!(
            response.json(),
            json!({"error": "需要验证 Web 访问密码", "web_auth_required": true}),
            "{method} {path}"
        );
    }
    assert!(
        !Path::new(&mkdir_path).exists(),
        "unauthorized mkdir must not create"
    );

    let wrong = request(
        addr,
        "GET",
        "/api/logs",
        &[("X-Web-Session", "wrong-token")],
        None,
    )
    .await;
    assert_eq!(wrong.status, 401);

    // X-Web-Session, Cookie and ?web_session= are all accepted forms.
    for (path, headers) in [
        ("/api/logs", vec![("X-Web-Session", "test-session-token")]),
        (
            "/api/logs",
            vec![("Cookie", "other=1; gyp_web_session=test-session-token")],
        ),
        ("/api/logs?web_session=test-session-token", vec![]),
    ] {
        let ok = request(addr, "GET", path, &headers, None).await;
        assert_eq!(ok.status, 200, "{path}");
    }
}

#[tokio::test]
async fn logs_report_filter_export_and_clear_contract() {
    let store = LogStore::new();
    // A host-side log entry arrives before HTTP-reported ones.
    store.log("INFO", "system", "系统启动", "");
    let addr = spawn(state(store, "", FsRoots::synthetic(vec![], vec![]))).await;

    let report = request(
        addr,
        "POST",
        "/api/logs/report",
        &auth_headers(),
        Some(r#"{"category":"download","level":"warning","message":"前端告警","details":"详情"}"#),
    )
    .await;
    assert_eq!(report.status, 200);
    assert_eq!(report.json(), json!({"ok": true}));

    let default_report = request(
        addr,
        "POST",
        "/api/logs/report",
        &[("X-Web-Session", "test-session-token")],
        None,
    )
    .await;
    assert_eq!(default_report.status, 200);
    assert_eq!(default_report.json(), json!({"ok": true}));

    let all = request(addr, "GET", "/api/logs", &auth_headers(), None).await;
    assert_eq!(all.status, 200);
    let payload = all.json();
    assert_eq!(payload["total"], 3);
    assert_eq!(payload["max_id"], 3);
    assert_eq!(
        payload["categories"],
        json!({"all": 3, "download": 1, "cloud": 0, "strm": 0, "system": 2})
    );
    let entries = payload["logs"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0]["id"], 1);
    assert_eq!(entries[0]["level"], "INFO");
    assert_eq!(entries[0]["category"], "system");
    assert_eq!(entries[0]["message"], "系统启动");
    assert!(entries[0]["ts"].as_f64().unwrap() > 0.0);
    assert_eq!(entries[1]["level"], "WARNING");
    assert_eq!(entries[1]["category"], "download");
    assert_eq!(entries[1]["message"], "🌐 [Web 前端] 前端告警");
    assert_eq!(entries[1]["details"], "详情");
    assert_eq!(entries[2]["level"], "ERROR");
    assert_eq!(entries[2]["category"], "system");
    assert_eq!(entries[2]["message"], "🌐 [Web 前端] 前端运行异常");
    assert_eq!(entries[2]["details"], "");

    let filtered = request(
        addr,
        "GET",
        "/api/logs?category=download&level=WARNING&keyword=前端&limit=1&since_id=1",
        &auth_headers(),
        None,
    )
    .await
    .json();
    assert_eq!(filtered["total"], 1);
    assert_eq!(filtered["logs"].as_array().unwrap().len(), 1);
    assert_eq!(filtered["logs"][0]["id"], 2);
    assert_eq!(filtered["categories"]["all"], 3);

    let since = request(
        addr,
        "GET",
        "/api/logs?since_id=9999",
        &auth_headers(),
        None,
    )
    .await
    .json();
    assert_eq!(since["total"], 0);
    assert_eq!(since["logs"].as_array().unwrap().len(), 0);
    assert_eq!(since["max_id"], 3);

    let bad_limit = request(
        addr,
        "GET",
        "/api/logs?limit=not-a-number&since_id=bad",
        &auth_headers(),
        None,
    )
    .await
    .json();
    assert_eq!(bad_limit["total"], 3);
    assert_eq!(bad_limit["logs"].as_array().unwrap().len(), 3);

    let export = request(addr, "GET", "/api/logs/export", &auth_headers(), None).await;
    assert_eq!(export.status, 200);
    assert_eq!(
        export.headers.get("content-type").map(String::as_str),
        Some("text/plain; charset=utf-8")
    );
    let disposition = export.headers.get("content-disposition").unwrap();
    assert!(disposition.starts_with("attachment; filename=\"guangyapan_logs_"));
    assert!(disposition.ends_with(".txt\""));
    let text = export.text();
    assert!(text.starts_with("# 光鸭网盘 fnOS 原生客户端系统运行日志\n# 导出时间: "));
    assert!(text.contains("# 记录条数: 3"));
    assert!(text.contains(&"-".repeat(60)));
    assert!(text.contains("[INFO   ] [system  ] 系统启动"));
    assert!(text.contains("[WARNING] [download] 🌐 [Web 前端] 前端告警\n    详情: 详情"));

    let clear = request(addr, "POST", "/api/logs/clear", &auth_headers(), None).await;
    assert_eq!(clear.status, 200);
    assert_eq!(clear.json(), json!({"success": true}));
    let after_clear = request(addr, "GET", "/api/logs", &auth_headers(), None)
        .await
        .json();
    assert_eq!(after_clear["total"], 1);
    assert_eq!(after_clear["max_id"], 4);
    let remaining = after_clear["logs"].as_array().unwrap();
    assert_eq!(remaining[0]["level"], "INFO");
    assert_eq!(remaining[0]["category"], "system");
    assert_eq!(remaining[0]["message"], "🧹 用户清空了系统运行日志");

    // Malformed payloads are rejected instead of silently defaulting.
    let bad_json = request(
        addr,
        "POST",
        "/api/logs/report",
        &auth_headers(),
        Some("{not json"),
    )
    .await;
    assert_eq!(bad_json.status, 400);
    assert!(
        bad_json.json()["error"]
            .as_str()
            .unwrap()
            .starts_with("请求格式无效")
    );
    let array_body = request(
        addr,
        "POST",
        "/api/logs/report",
        &auth_headers(),
        Some("[1,2]"),
    )
    .await;
    assert_eq!(array_body.status, 400);
    // Legacy-compatible coercions for message/details (numbers become text).
    let numeric = request(
        addr,
        "POST",
        "/api/logs/report",
        &auth_headers(),
        Some(r#"{"message":123,"details":456}"#),
    )
    .await;
    assert_eq!(numeric.status, 200);
    assert_eq!(numeric.json(), json!({"ok": true}));
    assert_eq!(
        numeric.headers.get("content-type").map(String::as_str),
        Some("application/json; charset=utf-8")
    );
    let after_numeric = request(addr, "GET", "/api/logs?limit=1", &auth_headers(), None)
        .await
        .json();
    assert_eq!(after_numeric["logs"][0]["message"], "🌐 [Web 前端] 123");
    assert_eq!(after_numeric["logs"][0]["details"], "456");

    // Falsy category values defaulted to "system" in legacy and stay compatible.
    for payload in [
        r#"{"category":null,"message":"cat-null"}"#,
        r#"{"category":false,"message":"cat-false"}"#,
        r#"{"category":0,"message":"cat-zero"}"#,
        r#"{"category":[],"message":"cat-empty"}"#,
    ] {
        let accepted = request(
            addr,
            "POST",
            "/api/logs/report",
            &auth_headers(),
            Some(payload),
        )
        .await;
        assert_eq!(accepted.status, 200, "{payload}");
    }
    // Non-string category (truthy) / level raised in legacy (500); keep safe 400.
    for payload in [
        r#"{"level":123}"#,
        r#"{"category":123}"#,
        r#"{"level":null}"#,
        r#"{"category":[1]}"#,
    ] {
        let rejected = request(
            addr,
            "POST",
            "/api/logs/report",
            &auth_headers(),
            Some(payload),
        )
        .await;
        assert_eq!(rejected.status, 400, "{payload}");
    }
    // Non-dict JSON stays a deliberate 400 (approved tightening).
    let array_body_again = request(
        addr,
        "POST",
        "/api/logs/report",
        &auth_headers(),
        Some("[1,2]"),
    )
    .await;
    assert_eq!(array_body_again.status, 400);
}

#[tokio::test]
async fn fs_check_file_mkdir_browse_contract() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().to_string_lossy().replace('\\', "/");
    let roots = FsRoots::synthetic(
        vec![json!({"name": "share [vol1]", "path": "/vol1/1000/share", "is_share": true})],
        vec![json!({"name": "💽 存储卷根目录 (/vol1)", "path": "/vol1", "is_volume": true})],
    );
    let addr = spawn(state(LogStore::new(), &root, roots)).await;

    // check-file sanitises names and defaults targetDir to download_dir.
    let checked = request(
        addr,
        "GET",
        "/api/fs/check-file?fileName=a%2Fb%3Ac.txt",
        &auth_headers(),
        None,
    )
    .await;
    assert_eq!(checked.status, 200);
    assert_eq!(
        checked.json(),
        json!({
            "exists": false,
            "path": format!("{root}/a_b_c.txt"),
            "suggestedName": "a_b_c.txt"
        })
    );

    std::fs::write(dir.path().join("a_b_c.txt"), b"one").unwrap();
    std::fs::write(dir.path().join("a_b_c (1).txt"), b"two").unwrap();
    let collision = request(
        addr,
        "GET",
        &format!("/api/fs/check-file?targetDir={root}&fileName=a%2Fb%3Ac.txt"),
        &auth_headers(),
        None,
    )
    .await
    .json();
    assert_eq!(collision["exists"], true);
    assert_eq!(collision["suggestedName"], "a_b_c (2).txt");
    assert_eq!(collision["path"], format!("{root}/a_b_c.txt"));

    let empty_name = request(
        addr,
        "GET",
        &format!("/api/fs/check-file?targetDir={root}"),
        &auth_headers(),
        None,
    )
    .await
    .json();
    assert_eq!(empty_name["path"], format!("{root}/unnamed"));

    // mkdir success + empty/non-string negatives; unauthorized already covered.
    let created = format!("{root}/新目录");
    let mkdir = request(
        addr,
        "POST",
        "/api/fs/mkdir",
        &auth_headers(),
        Some(&format!("{{\"path\":\"{created}\"}}")),
    )
    .await;
    assert_eq!(mkdir.status, 200);
    assert_eq!(mkdir.json(), json!({"success": true, "path": created}));
    assert!(Path::new(&created).is_dir());

    let trimmed = format!("  {created}-trimmed  ");
    let trimmed_path = format!("{created}-trimmed");
    let trimmed_resp = request(
        addr,
        "POST",
        "/api/fs/mkdir",
        &auth_headers(),
        Some(&json!({"path": trimmed}).to_string()),
    )
    .await;
    assert_eq!(trimmed_resp.status, 200);
    assert_eq!(
        trimmed_resp.json(),
        json!({"success": true, "path": trimmed_path})
    );
    assert!(Path::new(&trimmed_path).is_dir());
    let empty = request(
        addr,
        "POST",
        "/api/fs/mkdir",
        &auth_headers(),
        Some(r#"{"path":"   "}"#),
    )
    .await;
    assert_eq!(empty.status, 400);
    assert_eq!(empty.json(), json!({"error": "Empty path"}));
    let missing = request(addr, "POST", "/api/fs/mkdir", &auth_headers(), Some("{}")).await;
    assert_eq!(missing.status, 400);
    let wrong_type = request(
        addr,
        "POST",
        "/api/fs/mkdir",
        &auth_headers(),
        Some(r#"{"path":5}"#),
    )
    .await;
    assert_eq!(wrong_type.status, 400);
    let nul_path = request(
        addr,
        "POST",
        "/api/fs/mkdir",
        &auth_headers(),
        Some(r#"{"path":"bad\u0000path"}"#),
    )
    .await;
    assert_eq!(nul_path.status, 400);
    assert_eq!(nul_path.json(), json!({"error": "Invalid path"}));
    let bad_json = request(
        addr,
        "POST",
        "/api/fs/mkdir",
        &auth_headers(),
        Some("not-json"),
    )
    .await;
    assert_eq!(bad_json.status, 400);

    // browse without path returns configured roots.
    let roots_response = request(addr, "GET", "/api/fs/browse", &auth_headers(), None)
        .await
        .json();
    assert_eq!(roots_response["currentPath"], "");
    assert_eq!(roots_response["files"], json!([]));
    assert_eq!(roots_response["folders"].as_array().unwrap().len(), 2);
    assert_eq!(roots_response["folders"][0]["is_share"], true);
    assert_eq!(roots_response["folders"][1]["is_volume"], true);

    std::fs::write(dir.path().join(".hidden"), b"skip").unwrap();
    std::fs::write(dir.path().join("@eaDir"), b"skip").unwrap();
    let hidden_dir = dir.path().join(".git");
    std::fs::create_dir(&hidden_dir).unwrap();
    std::fs::create_dir(dir.path().join("1000")).unwrap();

    let folders_only = request(
        addr,
        "GET",
        &format!("/api/fs/browse?path={root}"),
        &auth_headers(),
        None,
    )
    .await
    .json();
    assert_eq!(folders_only["currentPath"], root);
    assert_eq!(folders_only["files"], json!([]));
    let free_bytes = folders_only["freeBytes"].as_u64().unwrap();
    let total_bytes = folders_only["totalBytes"].as_u64().unwrap();
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    {
        assert!(
            total_bytes > 0,
            "statvfs must report total capacity on Linux"
        );
        assert!(free_bytes <= total_bytes);
    }
    #[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
    {
        assert_eq!(free_bytes, 0);
        assert_eq!(total_bytes, 0);
    }
    let names: Vec<&str> = folders_only["folders"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item["name"].as_str())
        .collect();
    assert_eq!(names, vec!["新目录", "新目录-trimmed", "用户空间 (1000)"]);

    let with_files = request(
        addr,
        "GET",
        &format!("/api/fs/browse?path={root}&includeFiles=1"),
        &auth_headers(),
        None,
    )
    .await
    .json();
    let file_names: Vec<&str> = with_files["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item["name"].as_str())
        .collect();
    assert_eq!(file_names, vec!["a_b_c (1).txt", "a_b_c.txt"]);
    assert_eq!(with_files["files"][0]["size"], 3);
    assert_eq!(with_files["files"][0]["is_dir"], false);

    let missing_path = request(
        addr,
        "GET",
        &format!("/api/fs/browse?path={root}/nope"),
        &auth_headers(),
        None,
    )
    .await;
    assert_eq!(missing_path.status, 400);
    assert_eq!(
        missing_path.json(),
        json!({"error": "Path does not exist", "folders": [], "files": []})
    );

    let file_path = format!("{root}/a_b_c.txt");
    let not_dir = request(
        addr,
        "GET",
        &format!("/api/fs/browse?path={file_path}"),
        &auth_headers(),
        None,
    )
    .await;
    assert_eq!(not_dir.status, 500);
    assert_eq!(not_dir.json()["folders"], json!([]));
    assert_eq!(not_dir.json()["files"], json!([]));
}

#[tokio::test]
async fn fs_browse_fallback_roots_when_nothing_configured() {
    let roots = FsRoots {
        shares: vec![],
        volumes: vec![],
        fallback_home: Some("/home/tester".to_string()),
        fallback_root: true,
        synthetic: true,
    };
    let addr = spawn(state(LogStore::new(), "", roots)).await;
    let payload = request(addr, "GET", "/api/fs/browse", &auth_headers(), None)
        .await
        .json();
    let folders = payload["folders"].as_array().unwrap();
    assert_eq!(folders.len(), 2);
    assert_eq!(folders[0]["name"], "🏠 用户主目录 (/home/tester)");
    assert_eq!(folders[1]["name"], "根目录 (/)");
}

#[test]
fn log_file_persistence_rotation_and_clear() {
    let dir = TempDir::new().unwrap();
    let store = LogStore::with_limits(3, 160, Some(dir.path()));
    for index in 0..5 {
        store.log("INFO", "system", &format!("entry-{index}"), "detail");
    }
    let snapshot = store.get_logs(None, None, None, 0, 0);
    assert_eq!(snapshot["total"], 3);
    assert_eq!(snapshot["max_id"], 5);
    let ids: Vec<i64> = snapshot["logs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids, vec![3, 4, 5]);

    let log_path = dir.path().join("app.log");
    let rotated = dir.path().join("app.log.1");
    assert!(rotated.exists(), "rotation must create app.log.1");
    let rotated_text = std::fs::read_to_string(&rotated).unwrap();
    assert!(rotated_text.contains("[INFO   ] [system  ] entry-0"));
    assert!(rotated_text.contains("    详情: detail"));

    store.clear();
    let after = store.get_logs(None, None, None, 0, 0);
    assert_eq!(after["total"], 1);
    assert_eq!(after["max_id"], 6);
    let content = std::fs::read_to_string(&log_path).unwrap_or_default();
    assert!(content.is_empty() || content.contains("用户清空了系统运行日志"));

    let logs = LogStore::with_log_dir(dir.path());
    logs.log("warning", "Download", "hello", "");
    let text = std::fs::read_to_string(dir.path().join("app.log")).unwrap();
    assert!(text.contains("[WARNING] [download] hello"));
    assert!(logs.get_logs(None, None, None, 0, 0)["logs"][0]["level"] == "WARNING");
}

#[test]
fn sanitize_fs_name_matches_legacy_rules() {
    assert_eq!(sanitize_fs_name(""), "unnamed");
    assert_eq!(sanitize_fs_name("   "), "unnamed");
    assert_eq!(sanitize_fs_name("a/b\\c:d"), "a_b_c_d");
    assert_eq!(sanitize_fs_name("正常 文件名.txt"), "正常 文件名.txt");
}

#[test]
fn split_extension_matches_python_splitext_for_all_dot_names() {
    // Expected values captured from Python os.path.splitext.
    for (name, base, ext) in [
        ("..", "..", ""),
        ("...", "...", ""),
        (".a.b", ".a", ".b"),
        ("a..b", "a.", ".b"),
        ("a.", "a", "."),
        (".a", ".a", ""),
        ("a.b", "a", ".b"),
        ("..a", "..a", ""),
        ("plain", "plain", ""),
    ] {
        assert_eq!(
            fs::split_extension(name),
            (base.to_string(), ext.to_string()),
            "split_extension({name:?})"
        );
    }
}

#[tokio::test]
async fn check_file_exact_dotdot_suggestion_matches_legacy() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().to_string_lossy().replace('\\', "/");
    let addr = spawn(state(
        LogStore::new(),
        &root,
        FsRoots::synthetic(vec![], vec![]),
    ))
    .await;
    let response = request(
        addr,
        "GET",
        &format!("/api/fs/check-file?targetDir={root}&fileName=.."),
        &auth_headers(),
        None,
    )
    .await;
    assert_eq!(response.status, 200);
    let payload = response.json();
    assert_eq!(payload["exists"], true);
    assert_eq!(payload["suggestedName"], ".. (1)");

    // Traversal names are still sanitised under targetDir (approved difference).
    let escaped = request(
        addr,
        "GET",
        &format!("/api/fs/check-file?targetDir={root}&fileName=..%2Fescape.txt"),
        &auth_headers(),
        None,
    )
    .await
    .json();
    assert_eq!(escaped["suggestedName"], ".._escape.txt");
    assert_eq!(escaped["path"], format!("{root}/.._escape.txt"));
}

#[tokio::test]
async fn json_body_limit_allows_legacy_3mib_and_rejects_oversized_body() {
    assert_eq!(MAX_BODY_BYTES, 10 * 1024 * 1024);
    let addr = spawn(state(
        LogStore::new(),
        "",
        FsRoots::synthetic(vec![], vec![]),
    ))
    .await;

    // 3 MiB was rejected by axum's default ~2 MiB limit; legacy accepts up to 10 MiB.
    let body = format!("{{\"message\":\"large-{}\"}}", "x".repeat(3 * 1024 * 1024));
    let report = request(
        addr,
        "POST",
        "/api/logs/report",
        &auth_headers(),
        Some(&body),
    )
    .await;
    assert_eq!(report.status, 200);
    assert_eq!(report.json(), json!({"ok": true}));
    assert_eq!(
        report.headers.get("cache-control").map(String::as_str),
        Some("no-store")
    );

    // Over the cap returns a bounded JSON 413 (not axum's plain-text default).
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let small_addr = listener.local_addr().unwrap();
    let small_state = state(LogStore::new(), "", FsRoots::synthetic(vec![], vec![]));
    tokio::spawn(async move {
        let _ = axum::serve(listener, routes_with_body_limit(small_state, 32)).await;
    });
    let rejected = request(
        small_addr,
        "POST",
        "/api/logs/report",
        &auth_headers(),
        Some("{\"message\":\"this payload is longer than 32 bytes\"}"),
    )
    .await;
    assert_eq!(rejected.status, 413);
    assert_eq!(
        rejected.headers.get("cache-control").map(String::as_str),
        Some("no-store")
    );
    assert_eq!(rejected.json(), json!({"error": "JSON 请求体超出限制"}));
    let mkdir_rejected = request(
        small_addr,
        "POST",
        "/api/fs/mkdir",
        &auth_headers(),
        Some("{\"path\":\"a directory path longer than thirty-two bytes\"}"),
    )
    .await;
    assert_eq!(mkdir_rejected.status, 413);
    assert!(mkdir_rejected.json()["error"].is_string());
}

#[test]
fn d46_log_time_uses_local_offset_and_compact_export_name() {
    // 1700000000 = 2023-11-14 22:13:20 UTC -> +08:00 = 2023-11-15 06:13:20.
    let secs = 1_700_000_000;
    assert_eq!(
        logs::format_time_with_offset(secs, 8 * 3600),
        "2023-11-15 06:13:20"
    );
    assert_eq!(
        logs::format_compact_with_offset(secs, 8 * 3600),
        "20231115_061320"
    );
    // UTC fallback formatting matches the historical layout.
    assert_eq!(
        logs::format_time_with_offset(secs, 0),
        "2023-11-14 22:13:20"
    );
    // Production formatting always yields the legacy text layout.
    let produced = logs::format_time(secs);
    assert_eq!(produced.len(), 19, "{produced}");
    assert_eq!(produced.as_bytes()[10], b' ');
    assert_eq!(produced.as_bytes()[13], b':');
    assert_eq!(produced.as_bytes()[16], b':');
}

#[test]
fn d46_fs_roots_ttl_refreshes_only_discovered_states() {
    // Synthetic roots never hit the host filesystem and never refresh.
    let synthetic = FsState::new(
        FsRoots::synthetic(vec![json!({"name":"x","path":"/x"})], vec![]),
        "",
    );
    let first = synthetic.roots();
    assert_eq!(first.shares.len(), 1);
    synthetic.refresh_roots();
    assert_eq!(synthetic.roots().shares.len(), 1);
    // A discovered state with ttl=0 refreshes on every read without panicking.
    let discovered = FsState::with_ttl(FsRoots::discover(), "", std::time::Duration::ZERO, true);
    let _ = discovered.roots();
    let _ = discovered.refresh_roots();
}

#[test]
fn d46_disk_usage_reads_real_capacity_on_linux_or_falls_back_to_zero() {
    let (free, total) = fs::disk_usage(".");
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    {
        assert!(total > 0, "statvfs total must be real on Linux");
        assert!(free <= total);
    }
    #[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
    {
        assert_eq!((free, total), (0, 0));
    }
    // NUL bytes and missing paths fail closed.
    assert_eq!(fs::disk_usage("bad\0path"), (0, 0));
    assert_eq!(
        fs::disk_usage("/definitely/not/a/real/mount/for/d46"),
        (0, 0)
    );
}

#[tokio::test]
async fn d46_synthetic_fs_browse_respects_ttl_roots_and_returns_capacity_fields() {
    let roots = FsRoots::synthetic(
        vec![json!({"name":"share [vol1]","path":"/vol1/1000/share","is_share":true})],
        vec![],
    );
    let addr = spawn(state(LogStore::new(), "", roots)).await;
    let payload = request(addr, "GET", "/api/fs/browse", &auth_headers(), None)
        .await
        .json();
    assert_eq!(payload["folders"][0]["name"], "share [vol1]");
    // The directory listing still carries integer capacity fields (G-15).
    let dir = TempDir::new().unwrap();
    let listed = request(
        addr,
        "GET",
        &format!(
            "/api/fs/browse?path={}",
            dir.path().to_string_lossy().replace('\\', "/")
        ),
        &auth_headers(),
        None,
    )
    .await
    .json();
    assert!(listed["freeBytes"].is_u64());
    assert!(listed["totalBytes"].is_u64());
}

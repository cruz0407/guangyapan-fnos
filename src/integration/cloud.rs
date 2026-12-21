//! Restricted transport for an explicitly configured loopback HTTPS CONNECT proxy.
//! No direct routing, redirects, shell, user curlrc, token forwarding or TLS bypass.
use serde_json::{Value, json};
use std::io::Write;
use std::net::SocketAddr;
use std::process::{Command, Stdio};

pub(super) trait Cloud {
    fn post(&self, endpoint: &str, body: Value) -> Result<Value, String>;
}

pub(super) struct ProxyCloud;

impl Cloud for ProxyCloud {
    fn post(&self, endpoint: &str, body: Value) -> Result<Value, String> {
        let proxy = std::env::var("HTTPS_PROXY").unwrap_or_default();
        let addr = proxy
            .strip_prefix("http://")
            .and_then(|s| s.parse::<SocketAddr>().ok())
            .filter(|a| a.ip().is_loopback() && a.port() != 0)
            .ok_or("未配置隔离代理")?;
        let ca = std::env::var_os("SSL_CERT_FILE")
            .filter(|s| !s.is_empty())
            .ok_or("缺少代理证书")?;
        // Windows may select the system Schannel client ahead of PATH. Let
        // operators pin a CA-capable curl binary without changing system trust.
        let curl = std::env::var_os("GUANGYAPAN_CURL")
            .filter(|s| std::path::Path::new(s).is_absolute())
            .unwrap_or_else(|| "curl".into());
        let mut child = Command::new(curl)
            .args(["-q", "--silent", "--fail", "--proto", "=https", "--proxy"])
            .arg(format!("http://{addr}"))
            .args(["--noproxy", "", "--cacert"])
            .arg(ca)
            .args([
                "--connect-timeout",
                "3",
                "--max-time",
                "8",
                "--max-filesize",
                "4194304",
                "--header",
                "Content-Type: application/json",
                "--data-binary",
                "@-",
            ])
            .arg(format!(
                "https://api.guangyapan.com/cloudcollection/{endpoint}"
            ))
            .env_remove("GUANGYAPAN_INTEGRATION_TOKEN")
            .env_remove("SSLKEYLOGFILE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "无法启动 TLS 客户端")?;
        let written = child
            .stdin
            .take()
            .ok_or("请求写入失败")?
            .write_all(body.to_string().as_bytes());
        let output = child.wait_with_output().map_err(|_| "云端请求失败")?;
        if written.is_err() || !output.status.success() {
            return Err("云端请求失败".into());
        }
        let res: Value = serde_json::from_slice(&output.stdout).map_err(|_| "云端返回格式无效")?;
        if res["code"] != 0 {
            let msg = res["msg"].as_str().unwrap_or("云端请求失败");
            return Err(if msg.to_ascii_lowercase().contains("magnet:") {
                "云端请求失败".into()
            } else {
                msg.chars().take(256).collect()
            });
        }
        Ok(res["data"].clone())
    }
}

pub(super) fn resolve(cloud: &impl Cloud, job: &mut Value) -> Result<(), String> {
    let res = cloud.post("v1/resolve_res", json!({"url":job["magnet"]}))?;
    let bt = &res["btResInfo"];
    if job["name"] == "" {
        job["name"] = json!(
            bt["fileName"]
                .as_str()
                .or_else(|| bt["title"].as_str())
                .unwrap_or_default()
                .chars()
                .take(200)
                .collect::<String>()
        );
    }
    let names = job["selection"]["file_names"]
        .as_array()
        .ok_or("无效文件选择")?;
    let indexes = job["selection"]["file_indexes"]
        .as_array()
        .ok_or("无效文件选择")?;
    let mut expected = vec![];
    for file in bt["subfiles"].as_array().into_iter().flatten() {
        let name = file["fileName"]
            .as_str()
            .or_else(|| file["path"].as_str())
            .unwrap_or_default()
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default();
        let index = file["fileIndex"].as_u64();
        if (!names.is_empty() && !names.iter().any(|v| v == name))
            || (names.is_empty() && !indexes.is_empty() && !indexes.contains(&json!(index)))
        {
            continue;
        }
        expected.push(json!({
            "file_index": index, "file_name": name,
            "size": file["fileSize"].as_u64().or_else(||file["size"].as_u64()).unwrap_or_default(),
        }));
    }
    job["expected_files"] = Value::Array(expected);
    Ok(())
}

pub(super) fn submit(cloud: &impl Cloud, job: &Value) -> Result<String, String> {
    if let Some(id) = job["cloud_task_id"].as_str().filter(|s| !s.is_empty()) {
        cloud.post("v2/retry_task", json!({"taskIds":[id]}))?;
        return Ok(id.to_owned());
    }
    let mut request = json!({"url":job["magnet"],"parentId":job["cloud_parent_id"]});
    if job["name"].as_str().is_some_and(|s| !s.is_empty()) {
        request["newName"] = job["name"].clone();
    }
    let mut indexes = job["selection"]["file_indexes"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if indexes.is_empty()
        && job["selection"]["file_names"]
            .as_array()
            .is_some_and(|names| !names.is_empty())
    {
        indexes = job["expected_files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|f| f["file_index"].as_u64().map(Value::from))
            .collect();
        if indexes.is_empty() {
            return Err("所选文件不存在".into());
        }
    }
    if !indexes.is_empty() {
        request["fileIndexes"] = Value::Array(indexes);
    }
    let data = cloud.post("v1/create_task", request)?;
    data["taskId"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .ok_or_else(|| "未返回任务ID".into())
}

pub(super) fn poll(cloud: &impl Cloud, id: &str) -> Option<Value> {
    let data = cloud
        .post("v1/list_task", json!({"page":0,"pageSize":100,"type":0}))
        .ok()?;
    data["list"]
        .as_array()?
        .iter()
        .find(|t| t["taskId"] == id)
        .cloned()
}

pub(super) fn apply_task(job: &mut Value, task: &Value) {
    job["cloud_status"] = task["status"].clone();
    let failed = match &task["errCode"] {
        Value::Null => false,
        Value::String(s) => !matches!(s.trim(), "" | "0" | "null" | "None"),
        value => value != 0,
    };
    if task["status"] == 3 || task["status"] == "3" || failed {
        job["status"] = json!("failed");
        job["can_retry"] = json!(true);
        job["last_error"] = json!("云端离线失败");
        return;
    }
    let Some(file_id) = task["fileId"].as_str().filter(|s| !s.is_empty()) else {
        return;
    };
    // Folder expansion and multi-file matching need the separate cloud file port.
    if task["resType"] == 2
        || task["resType"] == "2"
        || ["files", "fileList", "subfiles"]
            .iter()
            .any(|key| task[key].as_array().is_some_and(|v| !v.is_empty()))
        || job["expected_files"]
            .as_array()
            .is_some_and(|f| f.len() > 1)
    {
        return;
    }
    let Some(name) = task["fileName"].as_str().filter(|s| !s.is_empty()) else {
        return;
    };
    if super::verify::leaf(name).is_err() {
        job["status"] = json!("failed");
        job["can_retry"] = json!(true);
        job["last_error"] = json!("云端文件名无效");
        return;
    }
    let size = task["fileSize"]
        .as_u64()
        .filter(|n| *n > 0)
        .or_else(|| job["expected_files"][0]["size"].as_u64())
        .unwrap_or_default();
    job["delivered_files"] = json!([{"file_id":file_id,"file_name":name,"size":size,"res_type":1}]);
    job["status"] = json!("cloud_done");
    job["cloud_done"] = json!(true);
}

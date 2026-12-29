use super::Command;
use crate::{config::ConfigStore, transfer_host, transfers::sanitize_fs_name};
use guangyapan_hash::{
    cloud::{CloudClient, CloudError, organize::Action as FileAction},
    hash::CancelToken,
    upload::{self, Progress},
};
use serde_json::{Value, json};
use std::{
    error::Error,
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

type CliResult = Result<(), Box<dyn Error>>;

fn progress(event: Progress) {
    match event {
        Progress::Hashing { .. } => (),
        Progress::HashReady => println!("[1/3] 哈希计算完成 (GCID/CID)"),
        Progress::Uploading {
            uploaded,
            total,
            percent,
        } => println!("[2/3] 上传中: {percent}% ({uploaded}/{total} bytes)"),
        Progress::Verifying => println!("[3/3] 云端校验中..."),
        Progress::FlashHit => println!("✅ 秒传命中! 100%"),
    }
}

fn local_error(err: io::Error) -> io::Error {
    if err.kind() == io::ErrorKind::NotFound {
        io::Error::new(err.kind(), format!("FileNotFoundError: {err}"))
    } else {
        err
    }
}

fn destination(id: &str, output: Option<PathBuf>) -> Result<PathBuf, &'static str> {
    let path = output
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from("."));
    let path = if path.is_dir() {
        let name = format!("download_{id}");
        if sanitize_fs_name(&name) != name {
            return Err("无效文件 ID");
        }
        path.join(name)
    } else {
        path
    };
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("无效输出路径")?;
    if sanitize_fs_name(name) != name {
        return Err("无效输出文件名");
    }
    Ok(path)
}

async fn download(store: ConfigStore, id: &str, output: Option<PathBuf>) -> CliResult {
    let path = destination(id, output)?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("无效输出路径")?;
    let parent = path.parent().and_then(Path::to_str).ok_or("无效下载目录")?;
    #[cfg(unix)]
    if parent.contains('\\') {
        return Err("无效下载目录".into());
    }
    let scheduler = transfer_host::scheduler(Arc::new(Mutex::new(store)));
    let task = scheduler.enqueue(id, name, parent, 0);
    println!("⬇️ 开始下载: {}", path.display());
    loop {
        let snapshot = scheduler.snapshot();
        let row = &snapshot[&task];
        match row["status"].as_str() {
            Some("completed") => {
                println!("✅ 下载完成: {}", path.display());
                return Ok(());
            }
            Some("failed" | "cancelled") | None => {
                return Err(row["error"]
                    .as_str()
                    .unwrap_or("下载失败")
                    .to_owned()
                    .into());
            }
            _ => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
}

fn text(v: &Value) -> String {
    v.as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| v.to_string())
}

/// Python compares JSON numbers numerically, so `2.0 == 2` and `100.0 == 100`.
fn numeric_eq(value: &Value, expected: f64) -> bool {
    value.as_f64() == Some(expected)
}

fn task_total(data: &Value, rows: usize) -> String {
    match &data["total"] {
        Value::Null => rows.to_string(),
        value => text(value),
    }
}

fn task_status(row: &Value) -> &'static str {
    // Official Skill 1.0.3 status codes: 2 completed, 3 failed, 5 partial.
    // Status alone decides; a placeholder progress/fileId must not downgrade
    // a finished task to "进行中".
    match guangyapan_hash::cloud::tasks::status(row) {
        Some(2) => "已完成",
        Some(3) => "失败",
        Some(5) => "部分完成",
        _ => "进行中",
    }
}

fn is_directory(row: &Value) -> bool {
    numeric_eq(&row["resType"], 2.0)
}

fn task_percent(row: &Value) -> String {
    if guangyapan_hash::cloud::tasks::status(row) == Some(2)
        && guangyapan_hash::cloud::tasks::progress(&row["progress"]).is_none()
    {
        return "100%".to_owned();
    }
    let value = match row.get("progress") {
        Some(Value::Null) => "None".to_owned(),
        Some(value) => text(value),
        None => "0".to_owned(),
    };
    format!("{value}%")
}

fn task_id_present(id: &Value) -> bool {
    match id {
        Value::String(value) => !value.is_empty(),
        Value::Number(number) => number.as_f64().is_some_and(|value| value != 0.0),
        Value::Bool(flag) => *flag,
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
        Value::Null => false,
    }
}

fn create_ok(reply: &Value) -> bool {
    numeric_eq(&reply["code"], 0.0) || reply["msg"] == "success"
}

fn table(data: &Value, tasks: bool) -> CliResult {
    let rows = data["list"].as_array().ok_or(CloudError::InvalidResponse)?;
    if tasks {
        println!("\n📋 离线任务总数: {}", task_total(data, rows.len()));
        println!(
            "{:<22} | {:<6} | {:<6} | 任务名称",
            "任务ID", "进度", "状态"
        );
    } else {
        println!("\n📂 文件总数: {}", rows.len());
        println!("{:<22} | {:<4} | {:<10} | 文件名", "ID", "类型", "大小");
    }
    println!("{}", "-".repeat(75));
    for row in rows {
        let name = text(&row["fileName"]);
        if tasks {
            let status = task_status(row);
            let pct = task_percent(row);
            println!(
                "{:<22} | {pct:<6} | {status:<6} | {name}",
                text(&row["taskId"])
            );
        } else {
            let (kind, size) = if is_directory(row) {
                ("目录", "--".to_owned())
            } else {
                (
                    "文件",
                    format!(
                        "{:.1}MB",
                        row["fileSize"].as_f64().unwrap_or_default() / 1048576.0
                    ),
                )
            };
            println!(
                "{:<22} | {kind:<4} | {size:<10} | {name}",
                text(&row["fileId"])
            );
        }
    }
    Ok(())
}

fn task_result(reply: Value, bt: bool) {
    let (success, failure) = if bt {
        ("BT种子任务已创建", "BT任务创建失败")
    } else {
        ("磁链任务已创建", "任务创建失败")
    };
    let id = &reply["data"]["taskId"];
    if task_id_present(id) {
        println!("✅ {success}! TaskID: {}", text(id));
    } else {
        println!(
            "❌ {failure}: {}",
            reply["msg"].as_str().unwrap_or("未知错误")
        );
    }
}

async fn organize(client: &CloudClient, action: FileAction, input: Value) -> CliResult {
    let reply = client.organize(action, &input).await?;
    println!("{reply}");
    if reply["success"] != true {
        return Err("存在失败或未确认项目，请核对逐项结果".into());
    }
    Ok(())
}

pub async fn run(command: Command, store: ConfigStore) -> CliResult {
    if let Command::Download { file_id, output } = command {
        return download(store, &file_id, output).await;
    }
    match &command {
        Command::Upload { file_path, .. } => {
            println!("⬆️ 开始上传: {}", file_path.display());
            file_path.metadata().map_err(local_error)?;
        }
        Command::Torrent { torrent_path, .. } => {
            torrent_path.metadata().map_err(local_error)?;
        }
        _ => (),
    }
    let physical = if matches!(command, Command::Upload { .. }) {
        Some(upload::wiring::physical_from_config(store.data()))
    } else {
        None
    };
    let client = CloudClient::from_env(&Value::Object(store.data().clone()))?;
    let account_id = store
        .data()
        .get("sub")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let store = Mutex::new(store);
    let client = client.with_persistence(move |patch| {
        let updates = patch.as_object().ok_or(CloudError::Persistence)?;
        store
            .lock()
            .map_err(|_| CloudError::Persistence)?
            .update(updates.clone())
            .map_err(|_| CloudError::Persistence)
    });
    match command {
        Command::Server { .. } | Command::Download { .. } | Command::UpdateWorker { .. } => {
            unreachable!("handled by host")
        }
        Command::List { parent_id } => table(
            &client
                .list_files(&parent_id.unwrap_or_default(), 0, 100, 3, 1)
                .await?,
            false,
        )?,
        Command::ReturnText { ids } => {
            let mut items = client.return_text(&ids).await?;
            // JSON escapes terminal controls even for untrusted file contents.
            if items.len() == 1 {
                println!("{}", items.remove(0)?);
            } else {
                let failed = items.iter().any(Result::is_err);
                println!(
                    "{}",
                    guangyapan_hash::cloud::text_preview::batch_response(items)
                );
                if failed {
                    return Err("部分文件预览失败，请检查各项错误码".into());
                }
            }
        }
        Command::Share { action } => {
            use std::io::Read;
            let mut input = Vec::new();
            io::stdin().lock().take(65537).read_to_end(&mut input)?;
            if input.len() > 65536 {
                return Err("分享参数过长".into());
            }
            let body = serde_json::from_slice(&input).map_err(|_| "需要从标准输入读取分享 JSON")?;
            let result = client.share(&action, body, &account_id).await?;
            println!("{result}");
        }
        Command::Tasks => table(&client.list_cloud_tasks(0, 20, 0).await?, true)?,
        Command::Magnet { url, dir, name } => task_result(
            client
                .cloud_add_magnet(&url, &dir, None, name.as_deref())
                .await?,
            false,
        ),
        Command::Torrent { torrent_path, dir } => {
            let bytes = std::fs::read(&torrent_path).map_err(local_error)?;
            let filename = torrent_path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or("无效种子文件名")?;
            task_result(
                client
                    .cloud_add_torrent(&bytes, filename, &dir, None, None)
                    .await?,
                true,
            );
        }
        Command::Rename { pairs } => {
            let (pairs, remainder) = pairs.as_chunks::<2>();
            if !remainder.is_empty() {
                return Err("请成对提供文件 ID 和新名称".into());
            }
            let items = pairs
                .iter()
                .map(|[id, name]| json!({"fileId":id,"newName":name}))
                .collect::<Vec<_>>();
            organize(&client, FileAction::Rename, json!({"items":items})).await?;
        }
        Command::Copy { ids, dir } => {
            organize(
                &client,
                FileAction::Copy,
                json!({"fileIds":ids,"targetParentId":dir}),
            )
            .await?
        }
        Command::CopyStatus { task_id } => {
            organize(&client, FileAction::CopyStatus, json!({"taskId":task_id})).await?
        }
        Command::Detail { ids } => {
            organize(&client, FileAction::Detail, json!({"fileIds":ids})).await?
        }
        Command::Mkdir { name, dir } => {
            let reply = client.create_folder(&name, &dir).await?;
            if create_ok(&reply) {
                println!("✅ 文件夹创建成功: {name}");
                if let Some(id) = reply["data"].get("fileId") {
                    println!("📁 文件夹 ID: {}", text(id));
                }
            } else {
                println!(
                    "❌ 文件夹创建失败: {} (代码: {})",
                    reply["msg"].as_str().unwrap_or("未知错误"),
                    reply["code"]
                );
            }
        }
        Command::Upload {
            file_path,
            dir,
            name,
        } => {
            let info = upload::upload_file(
                &client,
                &file_path,
                &dir,
                name.as_deref(),
                &CancelToken::new(),
                physical,
                progress,
            )
            .await
            .map_err(|err| err.to_string())?;
            println!("✅ 上传成功! 文件信息: {info}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn directory_outputs_do_not_allow_id_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let output = Some(dir.path().to_owned());
        assert_eq!(
            destination("f1", output.clone()).unwrap(),
            dir.path().join("download_f1")
        );
        for id in ["../outside", r"a\..\outside", "a:stream"] {
            assert!(destination(id, output.clone()).is_err());
        }
    }

    #[test]
    fn numeric_comparisons_match_legacy_float_integers() {
        assert!(numeric_eq(&json!(2), 2.0));
        assert!(numeric_eq(&json!(2.0), 2.0));
        assert!(numeric_eq(&json!(100.0), 100.0));
        assert!(numeric_eq(&json!(0.0), 0.0));
        assert!(!numeric_eq(&json!("2"), 2.0));
        assert!(!numeric_eq(&json!(true), 2.0));
        assert!(!numeric_eq(&json!(null), 0.0));
    }

    #[test]
    fn task_rows_accept_float_status_progress_and_total() {
        let done = json!({"status": 2.0, "progress": 100.0, "taskId": "ct-1"});
        assert_eq!(task_status(&done), "已完成");
        assert_eq!(task_percent(&done), "100.0%");
        let failed = json!({"status": 3.0, "progress": 0});
        assert_eq!(task_status(&failed), "失败");
        let running = json!({"status": 1.0, "progress": 40.5});
        assert_eq!(task_status(&running), "进行中");
        assert_eq!(task_percent(&running), "40.5%");
        assert_eq!(task_total(&json!({"total": 3.0}), 3), "3.0");
        assert_eq!(task_total(&json!({}), 3), "3");
    }

    #[test]
    fn list_rows_accept_float_res_type() {
        assert!(is_directory(&json!({"resType": 2.0})));
        assert!(is_directory(&json!({"resType": 2})));
        assert!(!is_directory(&json!({"resType": 1})));
        assert!(!is_directory(&json!({"resType": "2"})));
    }

    #[test]
    fn task_and_mkdir_responses_accept_float_zero_and_ids() {
        assert!(task_id_present(&json!(1.0)));
        assert!(task_id_present(&json!("ct-1")));
        assert!(!task_id_present(&json!(0.0)));
        assert!(!task_id_present(&json!("")));
        assert!(create_ok(&json!({"code": 0.0})));
        assert!(create_ok(&json!({"code": 400, "msg": "success"})));
        assert!(!create_ok(&json!({"code": 400, "msg": "failed"})));
    }
}

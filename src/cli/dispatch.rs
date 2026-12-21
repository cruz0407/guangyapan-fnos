use super::Command;
use crate::{config::ConfigStore, transfer_host, transfers::sanitize_fs_name};
use guangyapan_hash::{
    cloud::{CloudClient, CloudError},
    hash::CancelToken,
    upload::{self, Progress, UploadCloud},
};
use serde_json::Value;
use std::{
    error::Error,
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

type CliResult = Result<(), Box<dyn Error>>;

// The CLI only bridges the two shared ports. STS never crosses this boundary.
struct Flash<'a>(&'a CloudClient);
impl UploadCloud for Flash<'_> {
    type Error = CloudError;
    async fn upload_token(
        &self,
        name: &str,
        parent: &str,
        size: u64,
        md5: &str,
    ) -> Result<Value, CloudError> {
        self.0.upload_token(name, parent, size, md5).await
    }
    async fn check_flash(&self, task: &str, gcid: &str, cid: &str) -> Result<Value, CloudError> {
        self.0.check_flash(task, gcid, cid).await
    }
    async fn uploaded_file(&self, task: &str) -> Result<Value, CloudError> {
        self.0.uploaded_file(task).await
    }
}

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
fn table(data: &Value, tasks: bool) -> CliResult {
    let rows = data["list"].as_array().ok_or(CloudError::InvalidResponse)?;
    if tasks {
        println!(
            "\n📋 离线任务总数: {}",
            data["total"].as_u64().unwrap_or(rows.len() as u64)
        );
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
            let status = match row["status"].as_u64() {
                Some(2) if row["progress"] == 100 => "已完成",
                Some(3) => "失败",
                _ => "进行中",
            };
            let pct = format!(
                "{}%",
                row.get("progress").map(text).unwrap_or_else(|| "0".into())
            );
            println!(
                "{:<22} | {pct:<6} | {status:<6} | {name}",
                text(&row["taskId"])
            );
        } else {
            let (kind, size) = if row["resType"] == 2 {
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
    if id.as_str().is_some_and(|v| !v.is_empty()) || id.as_u64().is_some_and(|v| v > 0) {
        println!("✅ {success}! TaskID: {}", text(id));
    } else {
        println!(
            "❌ {failure}: {}",
            reply["msg"].as_str().unwrap_or("未知错误")
        );
    }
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
    let client = CloudClient::from_env(&Value::Object(store.data().clone()))?;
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
        Command::Server { .. } | Command::Download { .. } => unreachable!("handled by host"),
        Command::List { parent_id } => table(
            &client
                .list_files(&parent_id.unwrap_or_default(), 0, 100, 3, 1)
                .await?,
            false,
        )?,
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
        Command::Mkdir { name, dir } => {
            let reply = client.create_folder(&name, &dir).await?;
            if reply["code"] == 0 || reply["msg"] == "success" {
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
            let info = upload::upload_flash(
                &Flash(&client),
                &file_path,
                &dir,
                name.as_deref(),
                &CancelToken::new(),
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
}

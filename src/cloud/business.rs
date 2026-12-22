//! Remaining cloud business operations used by the Web host and CLI.
//! All requests go through the same isolated `CloudClient` transport; raw
//! envelopes are cleaned before they are returned or turned into errors.
use super::*;
use std::collections::HashSet;
use std::time::Duration;

/// Result of the legacy `/api/delete-file` call: business `code != 0` maps to
/// HTTP 400 with the legacy text, while transport/polling failures stay 500.
#[derive(Debug)]
pub enum DeleteFileError {
    Business(String),
    Other(CloudError),
}

impl DeleteFileError {
    pub fn message(&self) -> String {
        match self {
            DeleteFileError::Business(message) => message.clone(),
            DeleteFileError::Other(error) => error.to_string(),
        }
    }
}

impl From<CloudError> for DeleteFileError {
    fn from(error: CloudError) -> Self {
        DeleteFileError::Other(error)
    }
}

fn legacy_code_text(code: &Value) -> String {
    match code {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn code_ok(envelope: &Value) -> bool {
    match &envelope["code"] {
        Value::Null => true,
        value => value.as_f64() == Some(0.0),
    }
}

fn api_error(envelope: &Value, fallback: &str) -> CloudError {
    let message = envelope["msg"]
        .as_str()
        .filter(|value| !value.is_empty())
        .unwrap_or(fallback);
    CloudError::Api(message.chars().take(256).collect())
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|value| value != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

fn numeric_eq(value: &Value, expected: f64) -> bool {
    value.as_f64() == Some(expected)
}

fn folder_id(reply: &Value) -> Option<String> {
    match &reply["data"] {
        Value::Object(data) => data
            .get("fileId")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned),
        Value::String(value) if !value.trim().is_empty() => Some(value.clone()),
        _ => None,
    }
}

fn item_text(item: &Value, keys: &[&str]) -> String {
    for key in keys {
        if let Some(value) = item.get(*key) {
            if let Some(text) = value.as_str() {
                if !text.trim().is_empty() {
                    return text.trim().to_owned();
                }
            } else if !value.is_null() {
                let text = value.to_string();
                if !text.trim().is_empty() {
                    return text.trim().to_owned();
                }
            }
        }
    }
    String::new()
}

impl CloudClient {
    pub async fn get_user_assets(&self) -> Result<Value> {
        self.post("/assets/v1/get_assets", json!({})).await
    }

    pub async fn list_all_files(&self, parent: &str) -> Result<Vec<Value>> {
        let mut all = Vec::new();
        let mut seen = HashSet::new();
        for page in 0..500u32 {
            let data = self.list_files(parent, page, 100, 3, 1).await?;
            let items = data["list"].as_array().cloned().unwrap_or_default();
            if items.is_empty() {
                break;
            }
            let mut new_count = 0usize;
            for item in &items {
                let id = item["fileId"].as_str().unwrap_or("").trim().to_owned();
                if !id.is_empty() && seen.insert(id) {
                    all.push(item.clone());
                    new_count += 1;
                }
            }
            let total = data["total"]
                .as_u64()
                .or_else(|| data["totalCount"].as_u64())
                .unwrap_or(0);
            if new_count == 0
                || (total > 0 && all.len() as u64 >= total)
                || (total == 0 && items.len() < 100)
            {
                break;
            }
        }
        Ok(all)
    }

    pub async fn get_trash_list(&self, page: u32, page_size: u32) -> Result<Value> {
        checked(
            self.post(
                "/userres/v1/file/get_file_list",
                json!({
                    "dirType": 4,
                    "page": page,
                    "pageSize": page_size,
                    "orderBy": 12,
                    "sortType": 1
                }),
            )
            .await?,
        )
    }

    /// Public resolver for torrent files: returns the cleaned `data` object.
    pub async fn resolve_torrent(&self, bytes: &[u8], filename: &str) -> Result<Value> {
        let (content_type, body) = torrent_form(bytes, filename)?;
        let data = checked(
            self.send("/cloudcollection/v1/resolve_torrent", &content_type, body)
                .await?,
        )?;
        record_resolved_subfiles("", &data);
        Ok(data)
    }

    pub async fn create_folder_existing(&self, name: &str, parent: &str) -> Result<String> {
        let name = name.trim();
        if name.is_empty() {
            return Ok(parent.to_owned());
        }
        if let Ok(items) = self.list_all_files(parent).await
            && let Some(id) = find_folder(&items, name)
        {
            return Ok(id);
        }
        let reply = self.create_folder_for_upload(name, parent).await?;
        if code_ok(&reply)
            && let Some(id) = folder_id(&reply)
        {
            return Ok(id);
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        if let Ok(items) = self.list_all_files(parent).await
            && let Some(id) = find_folder(&items, name)
        {
            return Ok(id);
        }
        let code = match &reply["code"] {
            Value::Null => "null".to_owned(),
            other => other.to_string(),
        };
        let message = reply["msg"]
            .as_str()
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("创建文件夹失败 (code: {code})"));
        Err(CloudError::Api(message.chars().take(256).collect()))
    }

    pub async fn get_or_create_folder(&self, name: &str, parent: &str) -> Result<String> {
        self.create_folder_existing(name, parent).await
    }

    async fn poll_task_status(&self, task_id: &str, attempts: u32, delay: Duration) -> Result<()> {
        for attempt in 0..attempts {
            if attempt > 0 {
                tokio::time::sleep(delay).await;
            }
            let reply = match self
                .post("/userres/v1/get_task_status", json!({"taskId": task_id}))
                .await
            {
                Ok(reply) => reply,
                Err(_) => return Ok(()),
            };
            let data = &reply["data"];
            if numeric_eq(&data["status"], 2.0) {
                return Ok(());
            }
            if numeric_eq(&data["status"], 3.0) {
                let message = data["detail"]["msg"]
                    .as_str()
                    .filter(|value| !value.is_empty())
                    .unwrap_or("任务执行失败");
                return Err(CloudError::Api(message.chars().take(256).collect()));
            }
        }
        Ok(())
    }

    pub async fn delete_files(&self, ids: &[String]) -> Result<Value> {
        let reply = self
            .post("/userres/v1/file/delete_file", json!({"fileIds": ids}))
            .await?;
        if !code_ok(&reply) {
            return Err(api_error(&reply, "删除失败"));
        }
        if let Some(task) = reply["data"]["taskId"].as_str().filter(|s| !s.is_empty()) {
            self.poll_task_status(task, 16, Duration::from_millis(500))
                .await?;
        }
        Ok(reply)
    }

    pub async fn delete_file(&self, id: &str) -> Result<Value> {
        self.delete_files(&[id.to_owned()]).await
    }

    /// `/api/delete-file` legacy contract: a cloud business error is reported as
    /// `DeleteFileError::Business` (HTTP 400 + legacy text) while transport and
    /// task-polling failures stay `Other` (HTTP 500).
    pub async fn delete_file_batch(
        &self,
        ids: &[String],
    ) -> std::result::Result<Value, DeleteFileError> {
        let reply = self
            .post("/userres/v1/file/delete_file", json!({"fileIds": ids}))
            .await?;
        if !code_ok(&reply) {
            let message = reply["msg"]
                .as_str()
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    format!("删除失败 (错误码: {})", legacy_code_text(&reply["code"]))
                });
            return Err(DeleteFileError::Business(
                message.chars().take(256).collect(),
            ));
        }
        if let Some(task) = reply["data"]["taskId"].as_str().filter(|s| !s.is_empty()) {
            self.poll_task_status(task, 16, Duration::from_millis(500))
                .await?;
        }
        Ok(reply)
    }

    pub async fn move_files(&self, ids: &[String], parent: &str) -> Result<Value> {
        if ids.is_empty() {
            return Ok(json!({"code": 400, "msg": "请选择要移动的文件"}));
        }
        let body = json!({"fileIds": ids, "parentId": parent});
        let mut chosen: Option<Value> = None;
        let mut first_error: Option<CloudError> = None;
        match self.post("/userres/v1/file/move_file", body.clone()).await {
            Ok(reply) if code_ok(&reply) => chosen = Some(reply),
            Ok(reply) => chosen = Some(reply),
            Err(err) => first_error = Some(err),
        }
        let needs_alt = chosen.as_ref().is_none_or(|reply| !code_ok(reply));
        if needs_alt {
            match self.post("/nd.bizuserres.s/v1/file/move_file", body).await {
                Ok(alt) if code_ok(&alt) => chosen = Some(alt),
                Ok(alt) => {
                    if chosen.is_none() || chosen.as_ref().is_some_and(|reply| !code_ok(reply)) {
                        chosen = Some(alt);
                    }
                }
                Err(_) => (),
            }
        }
        let Some(reply) = chosen else {
            return Err(first_error.unwrap_or(CloudError::Transport));
        };
        if !code_ok(&reply) {
            return Err(api_error(&reply, "移动文件失败"));
        }
        if let Some(task) = reply["data"]["taskId"].as_str().filter(|s| !s.is_empty()) {
            self.poll_task_status(task, 30, Duration::from_millis(400))
                .await?;
        }
        Ok(reply)
    }

    pub async fn restore_trash_files(&self, ids: &[String]) -> Result<Value> {
        let reply = self
            .post("/userres/v1/file/recycle_file", json!({"fileIds": ids}))
            .await?;
        if !code_ok(&reply) {
            return Err(api_error(&reply, "还原回收站文件失败"));
        }
        if let Some(task) = reply["data"]["taskId"].as_str().filter(|s| !s.is_empty()) {
            let _ = self
                .poll_task_status(task, 16, Duration::from_millis(500))
                .await;
        }
        Ok(reply)
    }

    pub async fn clear_recycle_bin(&self) -> Result<Value> {
        let reply = self
            .post("/userres/v1/file/clear_recycle_bin", json!({}))
            .await?;
        if !code_ok(&reply) {
            return Err(api_error(&reply, "清空回收站失败"));
        }
        if let Some(task) = reply["data"]["taskId"].as_str().filter(|s| !s.is_empty()) {
            let _ = self
                .poll_task_status(task, 20, Duration::from_millis(500))
                .await;
        }
        Ok(reply)
    }

    pub async fn delete_cloud_tasks(&self, ids: &[String], delete_file: bool) -> Result<Value> {
        self.post(
            "/cloudcollection/v2/delete_task",
            json!({"taskIds": ids, "deleteFile": delete_file}),
        )
        .await
    }

    pub async fn delete_cloud_task(&self, id: &str, delete_file: bool) -> Result<Value> {
        self.delete_cloud_tasks(&[id.to_owned()], delete_file).await
    }

    pub async fn retry_cloud_task(&self, id: &str) -> Result<Value> {
        self.post("/cloudcollection/v2/retry_task", json!({"taskIds": [id]}))
            .await
    }

    pub async fn pause_cloud_task(&self, id: &str) -> Result<Value> {
        self.post("/cloudcollection/v2/pause_task", json!({"taskIds": [id]}))
            .await
    }

    pub async fn clear_cloud_task_records(&self) -> Result<Value> {
        let mut tasks: Vec<Value> = Vec::new();
        for page in 0..100u32 {
            let data = self.list_cloud_tasks(page, 100, 0).await?;
            let chunk = data["list"].as_array().cloned().unwrap_or_default();
            let chunk_len = chunk.len();
            tasks.extend(chunk);
            let total = data["total"].as_u64().unwrap_or(0);
            if chunk_len == 0 || chunk_len < 100 || (total > 0 && tasks.len() as u64 >= total) {
                break;
            }
        }
        let finished: Vec<Value> = tasks
            .iter()
            .filter(|task| {
                numeric_eq(&task["status"], 2.0)
                    || truthy(&task["fileId"])
                    || numeric_eq(&task["status"], 3.0)
                    || truthy(&task["errCode"])
            })
            .cloned()
            .collect();
        let ids: Vec<String> = finished
            .iter()
            .filter_map(|task| task["taskId"].as_str())
            .filter(|id| !id.trim().is_empty())
            .map(str::to_owned)
            .collect();
        let mut cleared = 0usize;
        let mut errors: Vec<String> = Vec::new();
        for batch in ids.chunks(50) {
            let result = match self.delete_cloud_tasks(batch, false).await {
                Ok(reply) => reply,
                Err(err) => json!({"code": -1, "msg": err.to_string()}),
            };
            if code_ok(&result) {
                cleared += batch.len();
                continue;
            }
            for id in batch {
                match self.delete_cloud_task(id, false).await {
                    Ok(one) if code_ok(&one) => cleared += 1,
                    Ok(one) => errors.push(
                        one["msg"]
                            .as_str()
                            .filter(|value| !value.is_empty())
                            .unwrap_or("删除失败")
                            .to_owned(),
                    ),
                    Err(err) => errors.push(err.to_string()),
                }
            }
        }
        errors.truncate(5);
        Ok(json!({
            "cleared": cleared,
            "failed": ids.len().saturating_sub(cleared),
            "total": tasks.len(),
            "errors": errors
        }))
    }
}

fn find_folder(items: &[Value], name: &str) -> Option<String> {
    for item in items {
        let item_name = item_text(item, &["name", "fileName"]);
        if item_name != name {
            continue;
        }
        let is_dir = numeric_eq(&item["resType"], 2.0) || truthy(&item["isDir"]);
        if is_dir {
            let id = item_text(item, &["fileId"]);
            if !id.is_empty() {
                return Some(id);
            }
        }
    }
    None
}

impl crate::upload::UploadCloud for CloudClient {
    type Error = CloudError;

    async fn upload_token(&self, name: &str, parent: &str, size: u64, md5: &str) -> Result<Value> {
        CloudClient::upload_transfer_token(self, name, parent, size, md5).await
    }

    async fn upload_token_hashed(
        &self,
        name: &str,
        parent: &str,
        size: u64,
        md5: &str,
        gcid: &str,
        cid: &str,
    ) -> Result<Value> {
        CloudClient::upload_transfer_token_hashed(self, name, parent, size, md5, gcid, cid).await
    }

    async fn resume_upload_token(
        &self,
        task: &str,
        size: u64,
        object_path: &str,
        provider: i64,
        gcid: &str,
        cid: &str,
    ) -> Result<Value> {
        CloudClient::upload_resume_token(self, task, size, object_path, provider, gcid, cid).await
    }

    async fn delete_upload_task(&self, task: &str) -> Result<Value> {
        CloudClient::delete_upload_task(self, task).await
    }

    async fn check_flash(&self, task: &str, gcid: &str, cid: &str) -> Result<Value> {
        CloudClient::check_flash(self, task, gcid, cid).await
    }

    async fn uploaded_file(&self, task: &str) -> Result<Value> {
        CloudClient::uploaded_file(self, task).await
    }
}

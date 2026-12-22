use super::*;
use contracts::{StsGrant, StsPort};
use std::path::Path;

/// Never serialize or log this plan; only poll after Flash or successful transfer.
pub enum UploadPlan {
    Instant { file_id: Option<String> },
    Flash { task_id: String },
    Transfer(PendingUpload),
}
pub struct PendingUpload {
    task: String,
    key: String,
    secret: String,
    token: String,
    endpoint: String,
    bucket: String,
    object: String,
}
fn field<'a>(value: &'a Value, key: &'static str) -> Result<&'a str> {
    value[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(CloudError::MissingField(key))
}
impl PendingUpload {
    fn parse(task: String, data: &Value) -> Result<Self> {
        if data["provider"] != 1 {
            return Err(CloudError::Provider);
        }
        let creds = &data["creds"];
        let key = field(creds, "accessKeyID")?.into();
        let secret = field(creds, "secretAccessKey")?.into();
        let token = field(creds, "sessionToken")?.into();
        let bucket = field(data, "bucketName")?;
        let endpoint = match field(data, "fullEndPoint") {
            Ok(v) => v.to_owned(),
            Err(_) => format!("https://{bucket}.{}", field(data, "endPoint")?),
        };
        let url = reqwest::Url::parse(&endpoint).map_err(|_| CloudError::InvalidResponse)?;
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(CloudError::InvalidResponse);
        }
        Ok(Self {
            task,
            key,
            secret,
            token,
            endpoint,
            bucket: bucket.into(),
            object: field(data, "objectPath")?.into(),
        })
    }
    /// The adapter must validate the endpoint against its allow-list before use.
    pub async fn transfer(self, port: &impl StsPort, path: &Path) -> Result<String> {
        let grant = StsGrant {
            access_key_id: &self.key,
            secret_access_key: &self.secret,
            session_token: &self.token,
            endpoint: &self.endpoint,
            bucket: &self.bucket,
            object_path: &self.object,
        };
        port.upload(grant, path).await?;
        Ok(self.task)
    }
}
fn transfer_text(value: &str, secrets: &[&str]) -> String {
    let text: String = value.chars().take(256).collect();
    let lower = text.to_ascii_lowercase();
    let unsafe_text = secrets
        .iter()
        .any(|secret| !secret.is_empty() && text.contains(secret))
        || text.chars().any(char::is_control)
        || [
            "http://",
            "https://",
            "magnet:",
            "bearer ",
            "access_token",
            "refresh_token",
            "signature=",
            "sessiontoken",
        ]
        .iter()
        .any(|marker| lower.contains(marker));
    if unsafe_text {
        "request rejected".to_owned()
    } else {
        text
    }
}

fn transfer_envelope(raw: Value, secrets: &[&str]) -> Value {
    let mut data = serde_json::Map::new();
    if let Some(source) = raw["data"].as_object() {
        for key in [
            "taskId",
            "provider",
            "fileId",
            "bucketName",
            "endPoint",
            "fullEndPoint",
            "objectPath",
        ] {
            if let Some(value) = source.get(key)
                && (value.is_string() || value.is_number() || value.is_boolean())
            {
                data.insert(key.to_owned(), value.clone());
            }
        }
        if let Some(creds) = source.get("creds").and_then(Value::as_object) {
            let mut selected = serde_json::Map::new();
            for key in ["accessKeyID", "secretAccessKey", "sessionToken"] {
                if let Some(value) = creds.get(key).and_then(Value::as_str) {
                    selected.insert(key.to_owned(), json!(value));
                }
            }
            if !selected.is_empty() {
                data.insert("creds".to_owned(), Value::Object(selected));
            }
        }
    }
    let code = raw.get("code").cloned().unwrap_or(Value::Null);
    let msg = raw["msg"]
        .as_str()
        .map(|text| transfer_text(text, secrets))
        .unwrap_or_else(|| "request rejected".to_owned());
    json!({"code": code, "msg": msg, "data": Value::Object(data)})
}

impl CloudClient {
    pub(super) async fn token_raw(
        &self,
        name: &str,
        parent: &str,
        size: u64,
        md5: &str,
    ) -> Result<(Value, Arc<Session>)> {
        self.token_raw_hashed(name, parent, size, md5, "", "").await
    }
    /// Official SDK sends MD5 below 1 MiB and GCID/CID at or above 1 MiB.
    pub(super) async fn token_raw_hashed(
        &self,
        name: &str,
        parent: &str,
        size: u64,
        md5: &str,
        gcid: &str,
        cid: &str,
    ) -> Result<(Value, Arc<Session>)> {
        let mut res = serde_json::Map::new();
        res.insert("fileSize".to_owned(), json!(size));
        if size >= 1024 * 1024 {
            if !gcid.is_empty() {
                res.insert("gcid".to_owned(), json!(gcid));
            }
            if !cid.is_empty() {
                res.insert("cid".to_owned(), json!(cid));
            }
        } else if !md5.is_empty() {
            res.insert("md5".to_owned(), json!(md5));
        }
        let body = json!({
            "capacity": 30,
            "name": name,
            "parentId": parent,
            "res": Value::Object(res)
        });
        self.authorized(
            "/userres/v2/get_res_center_token",
            "application/json",
            body.to_string().into_bytes(),
        )
        .await
    }
    /// Internal transfer envelope: keeps only the fields the upload module needs
    /// (task/provider/fileId, CNAME endpoint, bucket/object and STS credentials).
    /// Never log, persist or return this value to Web/CLI callers; errors remain
    /// sanitized by the upload module.
    pub async fn upload_transfer_token(
        &self,
        name: &str,
        parent: &str,
        size: u64,
        md5: &str,
    ) -> Result<Value> {
        let (raw, session) = self.token_raw(name, parent, size, md5).await?;
        Ok(transfer_envelope(raw, &[&session.access, &session.refresh]))
    }
    pub async fn upload_transfer_token_hashed(
        &self,
        name: &str,
        parent: &str,
        size: u64,
        md5: &str,
        gcid: &str,
        cid: &str,
    ) -> Result<Value> {
        let (raw, session) = self
            .token_raw_hashed(name, parent, size, md5, gcid, cid)
            .await?;
        Ok(transfer_envelope(raw, &[&session.access, &session.refresh]))
    }
    /// Official resume/STS-refresh request for an existing upload task.
    pub async fn upload_resume_token(
        &self,
        task: &str,
        size: u64,
        object_path: &str,
        provider: i64,
        gcid: &str,
        cid: &str,
    ) -> Result<Value> {
        let mut res = serde_json::Map::new();
        res.insert("fileSize".to_owned(), json!(size));
        if !gcid.is_empty() {
            res.insert("gcid".to_owned(), json!(gcid));
        }
        if !cid.is_empty() {
            res.insert("cid".to_owned(), json!(cid));
        }
        let body = json!({
            "taskId": task,
            "capacity": 30,
            "res": Value::Object(res),
            "object": {"objectPath": object_path, "provider": provider}
        });
        let (raw, session) = self
            .authorized(
                "/userres/v1/get_res_center_resume_token",
                "application/json",
                body.to_string().into_bytes(),
            )
            .await?;
        Ok(transfer_envelope(raw, &[&session.access, &session.refresh]))
    }
    /// Best-effort remote upload task cleanup used only on pre-commit cancel.
    pub async fn delete_upload_task(&self, task: &str) -> Result<Value> {
        let (raw, session) = self
            .authorized(
                "/userres/v1/file/delete_upload_task",
                "application/json",
                json!({"taskIds": [task]}).to_string().into_bytes(),
            )
            .await?;
        Ok(clean(
            project(raw, &[]),
            &[&session.access, &session.refresh],
            false,
        ))
    }
    pub async fn prepare_upload(
        &self,
        name: &str,
        parent: &str,
        size: u64,
        md5: &str,
        gcid: &str,
        cid: &str,
    ) -> Result<UploadPlan> {
        let (raw, session) = self.token_raw(name, parent, size, md5).await?;
        let data = &raw["data"];
        let safe = clean(
            project(raw.clone(), &["taskId", "fileId"]),
            &[&session.access, &session.refresh],
            false,
        );
        if raw["code"] == 156 {
            return Ok(UploadPlan::Instant {
                file_id: safe["data"]["fileId"].as_str().map(str::to_owned),
            });
        }
        let task = field(&safe["data"], "taskId")?.to_owned();
        if task == "[redacted]" {
            return Err(CloudError::InvalidResponse);
        }
        let flash = checked(self.check_flash(&task, gcid, cid).await?)?;
        match flash["canFlashUpload"].as_bool() {
            Some(true) => Ok(UploadPlan::Flash { task_id: task }),
            Some(false) => PendingUpload::parse(task, data).map(UploadPlan::Transfer),
            None => Err(CloudError::InvalidResponse),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_envelope_keeps_sts_fields_but_never_logs_account_secrets() {
        let raw = json!({
            "code": 0,
            "msg": "Account bearer leak",
            "data": {
                "taskId": "t-1",
                "provider": 1,
                "bucketName": "test-bucket",
                "endPoint": "oss.example.invalid",
                "fullEndPoint": "https://oss.example.invalid",
                "objectPath": "objects/a.bin",
                "creds": {
                    "accessKeyID": "AK",
                    "secretAccessKey": "SK",
                    "sessionToken": "STS"
                },
                "extra": "must-not-cross"
            }
        });
        let envelope = transfer_envelope(raw, &["Account bearer leak"]);
        assert_eq!(envelope["code"], 0);
        assert_eq!(envelope["msg"], "request rejected");
        assert_eq!(envelope["data"]["creds"]["secretAccessKey"], "SK");
        assert_eq!(
            envelope["data"]["fullEndPoint"],
            "https://oss.example.invalid"
        );
        assert!(envelope["data"].get("extra").is_none());
        assert!(!envelope["msg"].to_string().contains("Account"));

        let denied = transfer_envelope(
            json!({"code": 1, "msg": "token denied", "data": {}}),
            &["SECRET"],
        );
        assert_eq!(denied["msg"], "token denied");
    }
}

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
impl CloudClient {
    pub(super) async fn token_raw(
        &self,
        name: &str,
        parent: &str,
        size: u64,
        md5: &str,
    ) -> Result<(Value, Arc<Session>)> {
        let body =
            json!({"capacity":30,"name":name,"parentId":parent,"res":{"fileSize":size,"md5":md5}});
        self.authorized(
            "/userres/v2/get_res_center_token",
            "application/json",
            body.to_string().into_bytes(),
        )
        .await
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

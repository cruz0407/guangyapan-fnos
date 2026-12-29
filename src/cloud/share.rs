//! Skill 1.0.3 shares (reference C.5/C.6/C.9). The capability URL is parsed
//! locally, never fetched. Only the creator receives the URL and extraction code.
use super::{CloudClient, CloudError, business::map_search_data, clean, code_zero};
use reqwest::Url;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashSet;

#[cfg(test)]
mod tests;

#[derive(Debug, thiserror::Error, serde::Serialize)]
#[error("{code}: {error}")]
pub struct ShareError {
    pub code: String,
    pub error: &'static str,
    pub retryable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_code: Option<i64>,
}
type Result<T> = std::result::Result<T, ShareError>;
fn error(code: &str, message: &'static str) -> ShareError {
    ShareError {
        code: code.into(),
        error: message,
        retryable: false,
        api_code: None,
    }
}
fn invalid() -> ShareError {
    error(
        "INVALID_REQUEST",
        "请检查分享链接、文件选择、提取码及参数范围",
    )
}
fn malformed() -> ShareError {
    error("INVALID_API_RESPONSE", "云端分享响应不完整或格式异常")
}
fn unknown() -> ShareError {
    error(
        "REMOTE_RESULT_UNKNOWN",
        "提交结果未确认，云端可能已执行，请先核对，勿重复提交",
    )
}
fn unauthorized() -> ShareError {
    error("LOGIN_REQUIRED", "登录状态已失效，请重新登录")
}
fn business_error(code: i64) -> ShareError {
    let mut e = match code {
        200..=202 => error("SHARE_INVALID", "分享无效或已失效"),
        203 | 209 => error("SHARE_CODE_INVALID", "请检查分享提取码"),
        204 => error("SHARE_SELF_RESTORE", "不能转存自己的分享"),
        142 => error("REMOTE_DIRECTORY_NOT_FOUND", "目标目录不存在"),
        143 | 146 => error("REMOTE_FILE_NOT_FOUND", "文件不存在"),
        154 => error("REMOTE_TARGET_NOT_DIRECTORY", "目标不是目录"),
        160 => error("REMOTE_TARGET_CONFLICT", "目标已存在同名项目"),
        401 => unauthorized(),
        _ => error(&format!("REMOTE_API_ERROR_{code}"), "云端拒绝分享操作"),
    };
    if matches!(code, 127 | 429) {
        e.retryable = true;
        e.error = "操作过于频繁，请稍后重试";
    }
    e.api_code = Some(code);
    e
}
fn number(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_str()?.trim().parse().ok())
}
fn text(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.encode_utf16().count() <= max && !s.chars().any(char::is_control)
}
fn ids_valid(ids: &[String]) -> bool {
    let mut seen = HashSet::new();
    (1..=100).contains(&ids.len()) && ids.iter().all(|id| text(id, 40) && seen.insert(id))
}
fn default_title(name: &str, count: usize) -> String {
    let mut units = 0;
    let mut title: String = name
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= 112
        })
        .collect();
    if count > 1 {
        title.push_str(&format!("等{count}个文件"));
    }
    title
}
struct Reference {
    id: String,
    code: Option<String>,
    share_code: String,
}
fn reference(raw: &str, code: Option<&str>) -> Result<Reference> {
    if !text(raw, 2048) || raw.contains(['\\', ' ']) {
        return Err(invalid());
    }
    let url = Url::parse(raw).map_err(|_| invalid())?;
    if url.scheme() != "https"
        || !matches!(
            url.host_str(),
            Some("guangyapan.com" | "www.guangyapan.com")
        )
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.query_pairs().any(|(key, _)| {
            let normalized = key.to_ascii_lowercase().replace(['_', '-'], "");
            [
                "token",
                "signature",
                "accesskey",
                "credential",
                "authorization",
                "signedurl",
                "secret",
            ]
            .iter()
            .any(|marker| normalized.contains(marker))
        })
    {
        return Err(invalid());
    }
    let mut parts = url
        .path_segments()
        .ok_or_else(invalid)?
        .filter(|s| !s.is_empty());
    parts.find(|s| *s == "s").ok_or_else(invalid)?;
    let id = parts.next().ok_or_else(invalid)?.to_owned();
    let query = |key: &str| {
        url.query_pairs()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
    };
    let code = code
        .map(str::to_owned)
        .or_else(|| query("code").filter(|v| !v.is_empty()));
    if code.as_ref().is_some_and(|s| !text(s, 64)) {
        return Err(invalid());
    }
    Ok(Reference {
        id,
        code,
        share_code: query("shareCode").unwrap_or_default(),
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Operation {
    Create {
        remote_ids: Vec<String>,
        title: Option<String>,
        code: Option<String>,
        share_type: Option<u8>,
        download_type: Option<u8>,
        validity_seconds: Option<u32>,
    },
    Search {
        share_url: String,
        code: Option<String>,
        keyword: String,
        page: Option<u32>,
        page_size: Option<u32>,
    },
    Roots {
        share_url: String,
        code: Option<String>,
    },
    Save {
        share_url: String,
        code: Option<String>,
        remote_ids: Option<Vec<String>>,
        target_parent_id: String,
    },
    Status {
        task_id: String,
    },
}
fn parse(action: &str, body: Value) -> Result<Operation> {
    if body
        .as_object()
        .is_none_or(|o| o.values().any(Value::is_null))
    {
        return Err(invalid());
    }
    let op: Operation = serde_json::from_value(json!({(action):body})).map_err(|_| invalid())?;
    let valid = match &op {
        Operation::Create {
            remote_ids,
            title,
            code,
            share_type,
            download_type,
            validity_seconds,
        } => {
            ids_valid(remote_ids)
                && title.as_ref().is_none_or(|v| text(v, 255))
                && validity_seconds.unwrap_or(0) <= 31_536_000
                && download_type.unwrap_or(1) <= 1
                && match share_type.unwrap_or(1) {
                    0 | 1 => code.is_none(),
                    2 => code.as_ref().is_some_and(|s| {
                        s.len() == 4 && s.bytes().all(|b| b.is_ascii_alphanumeric())
                    }),
                    _ => false,
                }
        }
        Operation::Search {
            keyword,
            page,
            page_size,
            ..
        } => {
            text(keyword, 512)
                && page.unwrap_or(0) <= 10_000_000
                && (1..=100).contains(&page_size.unwrap_or(100))
        }
        Operation::Save {
            remote_ids,
            target_parent_id,
            ..
        } => {
            remote_ids.as_deref().is_none_or(ids_valid)
                && !target_parent_id.contains('*')
                && (target_parent_id.is_empty() || text(target_parent_id, 512))
        }
        Operation::Roots { .. } => true,
        Operation::Status { task_id } => task_valid(task_id),
    };
    if !valid {
        return Err(invalid());
    }
    match &op {
        Operation::Search {
            share_url, code, ..
        }
        | Operation::Save {
            share_url, code, ..
        }
        | Operation::Roots { share_url, code } => {
            reference(share_url, code.as_deref())?;
        }
        _ => (),
    }
    Ok(op)
}
fn task_valid(id: &str) -> bool {
    text(id, 128)
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}

struct Request<'a> {
    client: &'a CloudClient,
    epoch: u64,
}
const CREATE: &str = "/userres/v1/share_file";
const SAVE: &str = "/userres/v1/restore_share";
const ACCESS: &str = "/userres/v1/get_share_access_token";
impl Request<'_> {
    async fn post(&self, path: &'static str, body: Value) -> Result<Value> {
        let write = matches!(path, CREATE | SAVE);
        let (mut reply, session) = self
            .client
            .authorized_in_epoch(
                path,
                "application/json",
                body.to_string().into_bytes(),
                Some(self.epoch),
                false,
            )
            .await
            .map_err(|e| match e {
                CloudError::Unauthorized => unauthorized(),
                CloudError::Http(429) => business_error(429),
                CloudError::Http(n @ 400..=499) if !matches!(n, 408 | 499) => {
                    business_error(i64::from(n))
                }
                _ if write => unknown(),
                CloudError::InvalidResponse => malformed(),
                _ => ShareError {
                    retryable: true,
                    ..error("REMOTE_UNAVAILABLE", "云端暂不可用，请稍后重试")
                },
            })?;
        if self.client.session.lock().await.epoch != self.epoch {
            return Err(unauthorized());
        }
        if !code_zero(&reply["code"]) {
            return Err(match number(&reply["code"]) {
                Some(n) => business_error(n),
                None if write => unknown(),
                None => malformed(),
            });
        }
        // Never project an upstream message, capability or task detail by default.
        let mut data = reply["data"].take();
        if data["data"].is_object() {
            data = data["data"].take();
        }
        if !data.is_object() {
            return Err(if write { unknown() } else { malformed() });
        }
        // These two capabilities are removed by generic clean(). Extract only
        // the required field, then sanitize all ordinary metadata as usual.
        let special = match path {
            ACCESS => Some("accessToken"),
            CREATE => Some("shareUrl"),
            _ => None,
        };
        let secrets = [
            session.access.as_str(),
            session.refresh.as_str(),
            body["accessToken"].as_str().unwrap_or(""),
        ];
        let capability = special
            .and_then(|key| data[key].as_str())
            .filter(|s| !secrets.iter().any(|k| !k.is_empty() && s.contains(k)))
            .map(str::to_owned);
        let mut data = clean(data, &secrets, false);
        if let Some(key) = special {
            data[key] = json!(capability);
        }
        Ok(data)
    }
    async fn info(&self, id: &str) -> Result<Value> {
        let mut data = self
            .post("/userres/v1/file/get_info_by_file_id", json!({"fileId":id}))
            .await?;
        if data["fileInfo"].is_object() {
            data = data["fileInfo"].take();
        }
        if data["fileId"] != id {
            return Err(business_error(143));
        }
        Ok(data)
    }
    async fn access(&self, r: &Reference) -> Result<String> {
        let mut body = json!({"shareId":r.id});
        if let Some(code) = &r.code {
            body["code"] = json!(code);
        }
        let data = self.post(ACCESS, body).await?;
        data["accessToken"]
            .as_str()
            .filter(|s| text(s, 16384))
            .map(str::to_owned)
            .ok_or_else(malformed)
    }
    async fn roots(&self, token: &str) -> Result<Vec<Value>> {
        let mut seen = HashSet::new();
        let mut cursor = json!(0);
        let mut rows = Vec::new();
        loop {
            if !seen.insert(cursor.to_string()) || seen.len() > 101 {
                return Err(malformed());
            }
            let data = self.post("/userres/v1/get_share_page_files_list", json!({
                "accessToken":token, "cursor":cursor, "pageSize":100, "orderBy":0, "sortType":0
            })).await?;
            let list = match &data["list"] {
                Value::Null => &[][..],
                Value::Array(list) => list.as_slice(),
                _ => return Err(malformed()),
            };
            if rows.len() + list.len() > 100 {
                return Err(error(
                    "TOO_MANY_SHARE_ROOTS",
                    "分享根目录超过 100 项，请搜索后选择要转存的项目",
                ));
            }
            rows.extend_from_slice(list);
            match &data["hasMore"] {
                Value::Bool(false) | Value::Null => break,
                Value::Bool(true) => (),
                flag if number(flag) == Some(0) || flag == "false" => break,
                flag if number(flag) == Some(1) || flag == "true" => (),
                _ => return Err(malformed()),
            }
            cursor = data["cursor"].clone();
            if !(cursor.is_number() || cursor.as_str().is_some_and(|s| text(s, 512))) {
                return Err(malformed());
            }
        }
        if rows.is_empty() {
            return Err(ShareError {
                retryable: true,
                ..error(
                    "SHARE_CONTENT_UNAVAILABLE",
                    "暂时没有可见的分享内容，请稍后重试",
                )
            });
        }
        let ids = root_ids(&rows)?;
        if !ids_valid(&ids) {
            return Err(malformed());
        }
        Ok(rows)
    }
}
fn root_ids(rows: &[Value]) -> Result<Vec<String>> {
    rows.iter()
        .map(|row| {
            row["fileId"]
                .as_str()
                .filter(|id| *id != "[redacted]")
                .map(str::to_owned)
                .ok_or_else(malformed)
        })
        .collect()
}

// Only expose the ordinary file fields used by the existing search UI. Do
// not leak a capability if a server echoes it in an otherwise safe field.
fn search_result(mut data: Value, reference: &Reference, page: u32, size: u32) -> Result<Value> {
    for key in ["page", "pageSize", "total"] {
        if let Some(n) = number(&data[key]) {
            data[key] = json!(n);
        }
    }
    let key = ["items", "list", "records"]
        .into_iter()
        .find(|key| data.get(key).is_some());
    let count = if let Some(key) = key {
        let items = data[key].as_array_mut().ok_or_else(malformed)?;
        if items.len() > size as usize {
            return Err(malformed());
        }
        for item in items.iter_mut() {
            if number(&item["resType"]) == Some(2) {
                item["resType"] = json!(2);
            }
            if let Some(value) = item.get("fileSize").or_else(|| item.get("size"))
                && !matches!(number(value), Some(0..=9_007_199_254_740_991))
            {
                return Err(malformed());
            }
        }
        items.len()
    } else {
        0
    };
    let mut result = map_search_data(&data, page, size);
    let items = result["items"].as_array_mut().ok_or_else(malformed)?;
    if items.len() != count {
        return Err(malformed());
    }
    protect_fields(items, reference)?;
    Ok(result)
}

fn protect_fields(items: &mut [Value], reference: &Reference) -> Result<()> {
    let codes = [
        reference.code.as_deref().unwrap_or(""),
        &reference.share_code,
    ];
    for item in items {
        for key in ["id", "name", "parent_id"] {
            let field = item[key].as_str().unwrap_or_default();
            if codes.iter().any(|code| {
                !code.is_empty() && (field == *code || (code.len() >= 4 && field.contains(code)))
            }) {
                if key == "id" {
                    return Err(malformed());
                }
                item[key] = json!("[redacted]");
            }
        }
        if item["id"] == "[redacted]" || item["id"].as_str().is_none_or(|s| !text(s, 40)) {
            return Err(malformed());
        }
    }
    Ok(())
}

impl CloudClient {
    /// One operation per call. A successful save returns a receipt, not a claim
    /// of completion. Poll `status` with that receipt, never replay a write.
    pub async fn share(&self, action: &str, body: Value, account_id: &str) -> Result<Value> {
        let op = parse(action, body)?;
        if !self.has_credentials() {
            return Err(unauthorized());
        }
        let req = Request {
            client: self,
            epoch: self.session.lock().await.epoch,
        };
        match op {
            Operation::Create {
                remote_ids,
                title,
                code,
                share_type,
                download_type,
                validity_seconds,
            } => {
                let mut title = title;
                for id in &remote_ids {
                    let row = req.info(id).await?;
                    if ["auditStatus", "shareAuditStatus"]
                        .iter()
                        .any(|k| number(&row[k]) == Some(3))
                    {
                        return Err(error("SHARE_FILE_REJECTED", "所选文件不允许分享"));
                    }
                    if title.is_none() {
                        let name = row["fileName"]
                            .as_str()
                            .filter(|s| !s.is_empty() && *s != "[redacted]")
                            .ok_or_else(malformed)?;
                        title = Some(default_title(name, remote_ids.len()));
                    }
                }
                let kind = share_type.unwrap_or(1);
                let data = req.post(CREATE,json!({
                    "fileIds":remote_ids, "title":title, "code":code.as_deref().unwrap_or(""),
                    "shareType":kind, "validateDuration":validity_seconds.unwrap_or(0),
                    "maxRestoreCount":0, "downloadType":download_type.unwrap_or(1)
                })).await?;
                let url = data["shareUrl"].as_str().ok_or_else(unknown)?;
                reference(url, None).map_err(|_| unknown())?;
                let mut result = json!({"title":title,"shareUrl":url});
                if kind != 0 {
                    let actual = data["code"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .or(code.as_deref())
                        .filter(|s| text(s, 64) && *s != "[redacted]")
                        .ok_or_else(unknown)?;
                    result["code"] = json!(actual);
                }
                Ok(result)
            }
            Operation::Search {
                share_url,
                code,
                keyword,
                page,
                page_size,
            } => {
                let r = reference(&share_url, code.as_deref())?;
                let token = req.access(&r).await?;
                let (page, size) = (page.unwrap_or(0), page_size.unwrap_or(100));
                let data = req
                    .post(
                        "/userres/v1/share_page_search_files",
                        json!({"accessToken":token,"keyword":keyword,"page":page,"pageSize":size}),
                    )
                    .await?;
                search_result(data, &r, page, size)
            }
            Operation::Roots { share_url, code } => {
                let r = reference(&share_url, code.as_deref())?;
                let token = req.access(&r).await?;
                let rows = req.roots(&token).await?;
                search_result(
                    json!({"total":rows.len(),"list":rows,"hasMore":false}),
                    &r,
                    0,
                    100,
                )
            }
            Operation::Save {
                share_url,
                code,
                remote_ids,
                target_parent_id,
            } => {
                let r = reference(&share_url, code.as_deref())?;
                if !target_parent_id.is_empty()
                    && number(&req.info(&target_parent_id).await?["resType"]) != Some(2)
                {
                    return Err(business_error(154));
                }
                let token = req.access(&r).await?;
                let summary = req
                    .post(
                        "/userres/v1/get_share_summary",
                        json!({"shareId":r.id,"needFileNum":false}),
                    )
                    .await?;
                if !account_id.is_empty() && summary["userId"] == account_id {
                    return Err(business_error(204));
                }
                let ids = if let Some(ids) = remote_ids {
                    let details = req
                        .post(
                            "/userres/v1/get_share_file_detail",
                            json!({"accessToken":token,"fileIds":ids}),
                        )
                        .await?;
                    let rows = details["list"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or_default();
                    if ids
                        .iter()
                        .any(|id| !rows.iter().any(|row| row["fileId"] == *id))
                    {
                        return Err(error(
                            "SHARE_FILE_NOT_FOUND",
                            "分享中找不到所选文件，请重新选择",
                        ));
                    }
                    ids
                } else {
                    root_ids(&req.roots(&token).await?)?
                };
                let data = req.post(SAVE,json!({
                    "accessToken":token, "fileIds":ids, "parentId":target_parent_id, "shareCode":r.share_code
                })).await?;
                let id = data["taskId"]
                    .as_str()
                    .filter(|s| task_valid(s))
                    .ok_or_else(unknown)?;
                Ok(json!({"task_id":id,"state":"SUBMITTED","count":ids.len()}))
            }
            Operation::Status { task_id } => {
                let data = req
                    .post("/userres/v1/get_task_status", json!({"taskId":task_id}))
                    .await?;
                let state = match number(&data["status"]) {
                    Some(0) => "PENDING",
                    Some(1) => "RUNNING",
                    Some(2) => "COMPLETED",
                    Some(3) => {
                        return Err(ShareError {
                            api_code: number(&data["detail"]["code"]),
                            ..error("REMOTE_OPERATION_FAILED", "云端转存任务失败")
                        });
                    }
                    _ => {
                        return Err(ShareError {
                            retryable: true,
                            ..error(
                                "REMOTE_TASK_STATUS_UNAVAILABLE",
                                "暂时无法确认转存结果，请继续查询原任务",
                            )
                        });
                    }
                };
                Ok(json!({"task_id":task_id,"state":state}))
            }
        }
    }
}

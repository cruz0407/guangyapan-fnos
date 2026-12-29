//! In-memory Skill 1.0.3 return_text. Never attach remote messages, signed
//! URLs, source errors or blob bytes to diagnostics.
use super::{CloudClient, CloudError, DOWNLOAD, RESOURCE_DOMAINS, code_zero};
use aws_lc_rs::digest::{SHA256, digest};
use serde_json::{Value, json};

const MAX_BYTES: usize = 1024 * 1024;
const MAX_UNITS: usize = 200_000;
const BINARY: &str = "pdf zip rar 7z gz bz2 xz tar doc docx xls xlsx ppt pptx png jpg jpeg gif webp bmp ico heic mp3 mp4 mov mkv wav flac exe dll sqlite db bin";

#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("{code}: {message}")]
pub struct PreviewError {
    pub code: &'static str,
    pub message: &'static str,
    pub status: u16,
}

type Result<T> = std::result::Result<T, PreviewError>;
const fn error(status: u16, code: &'static str, message: &'static str) -> PreviewError {
    PreviewError {
        status,
        code,
        message,
    }
}
const LIMIT: PreviewError = error(
    413,
    "TEXT_LIMIT_EXCEEDED",
    "单文件或整批超过 1 MiB 或 200,000 个 UTF-16 代码单元",
);
const INVALID: PreviewError = error(502, "INVALID_API_RESPONSE", "云端返回的文件信息无效");
const LOGIN: PreviewError = error(401, "LOGIN_REQUIRED", "请重新登录网盘");
const DENIED: PreviewError = error(403, "PERMISSION_DENIED", "无权读取此文件");
const DOWNLOAD_FAILED: PreviewError = error(502, "DOWNLOAD_FAILED", "无法安全下载文本，请稍后重试");
const NOT_TEXT: PreviewError = error(422, "NOT_A_TEXT_FILE", "目录或已知二进制格式不支持文本预览");
const MISSING: PreviewError = error(404, "REMOTE_FILE_NOT_FOUND", "远端文件不存在");

fn cloud_error(err: CloudError) -> PreviewError {
    match err {
        CloudError::Unauthorized | CloudError::Http(401) => LOGIN,
        CloudError::Http(403) => DENIED,
        CloudError::Http(404) => MISSING,
        CloudError::Http(429) => error(429, "RATE_LIMITED", "请求过于频繁，请稍后重试"),
        _ => error(502, "API_ERROR", "无法读取云端文件信息"),
    }
}

fn data(envelope: &Value) -> Result<&Value> {
    let code = &envelope["code"];
    if !code_zero(code) {
        return Err(match (number(code), code.as_str()) {
            (Some(143 | 146 | 149), _) | (_, Some("REMOTE_FILE_NOT_FOUND")) => MISSING,
            (Some(401 | 110 | 117 | 118), _) | (_, Some("LOGIN_REQUIRED")) => LOGIN,
            (Some(403 | 111 | 123 | 167 | 430), _) | (_, Some("PERMISSION_DENIED")) => DENIED,
            (Some(127 | 429), _) => cloud_error(CloudError::Http(429)),
            _ => error(502, "API_ERROR", "云端拒绝了读取请求，请检查文件与访问权限"),
        });
    }
    Ok(&envelope["data"])
}

fn number(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.trim().parse().ok())
}

fn check_info<'a>(id: &str, info: &'a Value) -> Result<&'a str> {
    let info = info.get("fileInfo").unwrap_or(info);
    if info.is_null() || number(&info["resType"]) == Some(2) {
        return Err(NOT_TEXT);
    }
    let name = info["fileName"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(INVALID)?;
    if name.rsplit_once('.').is_some_and(|(base, ext)| {
        !base.is_empty()
            && BINARY
                .split_whitespace()
                .any(|s| s.eq_ignore_ascii_case(ext))
    }) {
        return Err(NOT_TEXT);
    }
    if info["fileId"] != id || number(&info["resType"]) != Some(1) {
        return Err(INVALID);
    }
    if number(&info["fileSize"]).is_some_and(|n| n > MAX_BYTES as u64) {
        return Err(LIMIT);
    }
    Ok(name)
}

fn resource(raw: &str) -> Result<reqwest::Url> {
    let url = reqwest::Url::parse(raw).map_err(|_| DOWNLOAD_FAILED)?;
    let host = url.domain().ok_or(DOWNLOAD_FAILED)?;
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || raw.chars().any(char::is_control)
        || !RESOURCE_DOMAINS.iter().any(|domain| {
            host == *domain || host.strip_suffix(domain).is_some_and(|s| s.ends_with('.'))
        })
    {
        return Err(DOWNLOAD_FAILED);
    }
    Ok(url)
}

fn network(err: reqwest::Error) -> PreviewError {
    if err.is_timeout() {
        error(504, "API_TIMEOUT", "读取文本超时")
    } else {
        DOWNLOAD_FAILED
    }
}

#[derive(Default)]
struct Batch {
    bytes: usize,
    units: usize,
}
impl Batch {
    fn decode(&mut self, raw: &[u8]) -> Result<String> {
        if raw.len() > MAX_BYTES {
            return Err(LIMIT);
        }
        // TextDecoder('utf-8', {fatal:true}) strips exactly one initial BOM.
        let text = std::str::from_utf8(raw)
            .map_err(|_| error(422, "TEXT_DECODE_FAILED", "文件不是合法 UTF-8 文本"))?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let units = text.encode_utf16().count();
        if units > MAX_UNITS {
            return Err(LIMIT);
        }
        self.bytes += raw.len();
        self.units += units;
        if self.bytes > MAX_BYTES || self.units > MAX_UNITS {
            return Err(LIMIT);
        }
        Ok(text.to_owned())
    }
}

impl CloudClient {
    async fn preview_one(&self, id: &str, batch: &mut Batch, epoch: u64) -> Result<Value> {
        let post = |path, body: Value| {
            self.send_in_epoch(
                path,
                "application/json",
                body.to_string().into_bytes(),
                Some(epoch),
            )
        };
        let info = post("/userres/v1/file/get_info_by_file_id", json!({"fileId":id}))
            .await
            .map_err(cloud_error)?;
        let name = check_info(id, data(&info)?)?;
        let link = post(DOWNLOAD, json!({"fileId":id,"requestId":""}))
            .await
            .map_err(cloud_error)?;
        if self.session.lock().await.epoch != epoch {
            return Err(LOGIN);
        }
        let raw_url = data(&link)?["signedURL"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(error(502, "DOWNLOAD_URL_MISSING", "未取得文件下载地址"))?;
        // The shared HTTPS transport forbids redirects and sets a 30 s deadline.
        // No authorized() headers, cookies or device identifiers on this GET.
        let mut response = self
            .http
            .get(resource(raw_url)?)
            .send()
            .await
            .map_err(network)?;
        match response.status().as_u16() {
            200 => (),
            401 | 403 => return Err(DENIED),
            _ => return Err(DOWNLOAD_FAILED),
        }
        if response
            .content_length()
            .is_some_and(|n| n > MAX_BYTES as u64)
        {
            return Err(LIMIT);
        }
        let mut raw = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(network)? {
            if chunk.len() > MAX_BYTES - raw.len() {
                return Err(LIMIT);
            }
            raw.extend_from_slice(&chunk);
        }
        let content = batch.decode(&raw)?;
        let sha256 = crate::hash::hex_lower(digest(&SHA256, &raw).as_ref());
        Ok(json!({
            "content_trust": "untrusted", "artifact_id": id, "name": name,
            "bytes": raw.len(), "sha256": sha256, "content": content,
        }))
    }

    /// Ordered per-item outcomes. No partial content escapes an account change.
    pub async fn return_text(&self, ids: &[String]) -> Result<Vec<Result<Value>>> {
        if !(1..=10).contains(&ids.len())
            || ids.iter().any(|id| {
                id.trim().is_empty()
                    || id.encode_utf16().count() > 40
                    || id.chars().any(char::is_control)
            })
        {
            return Err(error(
                400,
                "INVALID_REQUEST",
                "请选择 1–10 个文件，每个文件 ID 为 1–40 个字符",
            ));
        }
        let epoch = {
            let slot = self.session.lock().await;
            if !self.has_credentials() {
                return Err(LOGIN);
            }
            slot.epoch
        };
        let mut batch = Batch::default();
        let mut items = Vec::with_capacity(ids.len());
        for id in ids {
            items.push(self.preview_one(id, &mut batch, epoch).await);
            if self.session.lock().await.epoch != epoch {
                return Err(LOGIN);
            }
        }
        Ok(items)
    }
}

pub fn batch_response(items: Vec<Result<Value>>) -> Value {
    let items: Vec<_> = items
        .into_iter()
        .map(|item| match item {
            Ok(result) => json!({"state":"SUCCEEDED","content_trust":"untrusted","result":result}),
            Err(err) => json!({"state":"FAILED","code":err.code,"message":err.message}),
        })
        .collect();
    json!({"items": items})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metadata_and_origins() {
        for ext in BINARY.split_whitespace() {
            assert_eq!(
                check_info(
                    "a",
                    &json!({"fileName":format!("test.{ext}"),"fileSize":9999999})
                )
                .unwrap_err()
                .code,
                NOT_TEXT.code
            );
        }
        for name in [
            ".env", "README", "a.json", "a.log", "a.md", "a.xml", "a.cfg", "a.html",
        ] {
            assert_eq!(
                check_info(
                    "a",
                    &json!({"fileName":name,"fileSize":MAX_BYTES,"resType":"1","fileId":"a"})
                )
                .unwrap(),
                name
            );
        }
        for url in [
            "http://127.0.0.1:8080/",
            "https://guangyapan.com.evil.test/",
            "https://badguangyapan.com/",
            "https://x@api.guangyapan.com/",
            "https://localhost/",
        ] {
            assert!(resource(url).is_err());
        }
        assert!(resource("https://bucket.oss.aliyuncs.com/blob").is_ok());
    }
    #[test]
    fn boundaries() {
        let mut batch = Batch::default();
        batch.decode("中".repeat(MAX_UNITS).as_bytes()).unwrap();
        assert_eq!(batch.decode(b"a").unwrap_err().code, LIMIT.code);
        assert_eq!(
            Batch::default()
                .decode(&vec![0xff; MAX_BYTES])
                .unwrap_err()
                .code,
            "TEXT_DECODE_FAILED"
        );
        assert_eq!(
            Batch::default()
                .decode(&vec![0xff; MAX_BYTES + 1])
                .unwrap_err()
                .code,
            LIMIT.code
        );
        assert_eq!(
            Batch::default()
                .decode(b"\xef\xbb\xbf\xef\xbb\xbf\0")
                .unwrap(),
            "\u{feff}\0"
        );
    }
}

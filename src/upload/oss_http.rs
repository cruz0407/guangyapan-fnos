//! Production OSS v1 (Aliyun) STS-signed physical transport.
//!
//! The session methods are synchronous and are only called on Tokio's blocking
//! pool (or a plain test thread). Each session owns a small current-thread
//! runtime for the async `reqwest` client. TLS verification and redirect
//! rejection are always enabled; loopback HTTP is accepted in unit tests only.
use super::UploadError as Error;
use super::oss::{OssSession, Part, RateLimiter, Report, StsProvider, Target};
use crate::hash::CancelToken;
use std::sync::Arc;
mod pacing;
use aws_lc_rs::hmac;
use base64::Engine as _;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, DATE, ETAG, HeaderValue};
use reqwest::redirect::Policy;
use reqwest::{Client, Method, Url};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::net::IpAddr;
use std::path::Path;
use std::time::{Duration, SystemTime};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_ATTEMPTS: u32 = 3;
const MAX_REPLY: usize = 1024 * 1024;
const PART_MIN: u64 = 1024 * 1024;
const PART_MAX: u64 = 8 * 1024 * 1024;
const MAX_PARTS: u64 = 10_000;
const READ_CHUNK: usize = 256 * 1024;
const OCTET: &str = "application/octet-stream";
const XML: &str = "application/xml";

/// Explicit allowlist (optional override) and bounded HTTP policy for the OSS
/// transport. The official multi-cloud endpoint domains of the provider in the
/// STS reply are always accepted; the override only adds extra exact hosts.
#[derive(Clone)]
pub struct OssConfig {
    allowed_hosts: Vec<String>,
    timeout: Duration,
    connect_timeout: Duration,
    attempts: u32,
    #[cfg(test)]
    fixed_time: Option<SystemTime>,
}

impl OssConfig {
    /// Build a config from optional extra exact hosts. An empty list is valid:
    /// the official provider domains are accepted by default, so physical uploads
    /// work without any user-supplied allowlist. Entries containing a scheme,
    /// path, wildcard, credentials or whitespace remain rejected.
    pub fn new<I, S>(hosts: I) -> Result<Self, Error>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut allowed = Vec::new();
        for raw in hosts {
            let host = raw
                .as_ref()
                .trim()
                .trim_end_matches('.')
                .to_ascii_lowercase();
            if host.is_empty()
                || host.contains(['/', '\\', '@', '*', ':', '?', '#'])
                || host.chars().any(char::is_whitespace)
            {
                return Err(Error::Config("allowed hosts"));
            }
            allowed.push(host);
        }
        allowed.sort();
        allowed.dedup();
        Ok(Self {
            allowed_hosts: allowed,
            timeout: DEFAULT_TIMEOUT,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            attempts: DEFAULT_ATTEMPTS,
            #[cfg(test)]
            fixed_time: None,
        })
    }

    /// Exact-host override match or the official endpoint domain table for the
    /// STS provider (mirrors the official SDK: Aliyun `aliyuncs.com`, COS
    /// `myqcloud.com`, OBS `myhuaweicloud.com`, TOS `volces.com`, plus
    /// `guangyapan.com` CNAMEs). An unknown/missing provider falls back to the
    /// union of those official domains, never to arbitrary hosts.
    fn allows_host(&self, provider: Option<u8>, host: &str) -> bool {
        if self.allowed_hosts.iter().any(|allowed| allowed == host) {
            return true;
        }
        if host.parse::<IpAddr>().is_ok() {
            return false;
        }
        const ALIYUN: &[&str] = &["aliyuncs.com", "guangyapan.com"];
        const TENCENT: &[&str] = &["myqcloud.com", "guangyapan.com"];
        const HUAWEI: &[&str] = &["myhuaweicloud.com", "guangyapan.com"];
        const VOLCENGINE: &[&str] = &["volces.com", "guangyapan.com"];
        const ALL: &[&str] = &[
            "aliyuncs.com",
            "myqcloud.com",
            "myhuaweicloud.com",
            "volces.com",
            "guangyapan.com",
        ];
        let domains: &[&str] = match provider {
            Some(1) => ALIYUN,
            Some(2) => TENCENT,
            Some(3) => HUAWEI,
            Some(4) => VOLCENGINE,
            _ => ALL,
        };
        domains
            .iter()
            .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")))
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn with_attempts(mut self, attempts: u32) -> Self {
        self.attempts = attempts.max(1);
        self
    }

    #[cfg(test)]
    pub(crate) fn with_fixed_time(mut self, time: SystemTime) -> Self {
        self.fixed_time = Some(time);
        self
    }
}

/// Concrete provider implementing `StsProvider` with signed OSS HTTP requests.
pub struct OssHttpProvider {
    config: OssConfig,
}

impl OssHttpProvider {
    pub fn new(config: OssConfig) -> Self {
        Self { config }
    }
}

impl StsProvider for OssHttpProvider {
    fn session(&self, target: Target<'_>) -> Result<Box<dyn OssSession>, Error> {
        let endpoint = validate_target(&self.config, &target)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| Error::Config("runtime"))?;
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(self.config.connect_timeout)
            .https_only(!cfg!(test))
            .build()
            .map_err(|_| Error::Config("http client"))?;
        Ok(Box::new(OssHttpSession {
            runtime,
            client,
            endpoint,
            bucket: target.bucket.to_owned(),
            object: target.object.to_owned(),
            access_key: target.access_key.to_owned(),
            secret: target.secret.to_owned(),
            session_token: target.session_token.to_owned(),
            attempts: self.config.attempts,
            timeout: self.config.timeout,
            limiter: None,
            cancel: CancelToken::new(),
            #[cfg(test)]
            fixed_time: self.config.fixed_time,
        }))
    }
}

/// Never derive Debug or log this value: it holds temporary STS credentials.
struct OssHttpSession {
    timeout: Duration,
    limiter: Option<Arc<dyn RateLimiter>>,
    cancel: CancelToken,
    runtime: tokio::runtime::Runtime,
    client: Client,
    endpoint: Url,
    bucket: String,
    object: String,
    access_key: String,
    secret: String,
    session_token: String,
    attempts: u32,
    #[cfg(test)]
    fixed_time: Option<SystemTime>,
}

struct HttpReply {
    etag: Option<String>,
    body: Vec<u8>,
}

enum Attempt {
    Ok(HttpReply),
    Retry,
    Fail(Error),
}

impl OssHttpSession {
    fn date(&self) -> String {
        #[cfg(test)]
        let now = self.fixed_time.unwrap_or_else(SystemTime::now);
        #[cfg(not(test))]
        let now = SystemTime::now();
        httpdate::fmt_http_date(now)
    }

    #[allow(clippy::too_many_arguments)]
    fn request(
        &self,
        method: Method,
        subresources: &[(&str, &str)],
        content_type: &str,
        body: Vec<u8>,
        op: &'static str,
        idempotent: bool,
    ) -> Result<HttpReply, Error> {
        let mut url = self.endpoint.clone();
        url.set_path(&format!("/{}", self.object));
        let mut sorted = subresources.to_vec();
        sorted.sort_by(|a, b| a.0.cmp(b.0));
        if sorted.is_empty() {
            url.set_query(None);
        } else {
            let query = sorted
                .iter()
                .map(|(k, v)| {
                    if v.is_empty() {
                        (*k).to_owned()
                    } else {
                        format!("{k}={}", percent_encode(v))
                    }
                })
                .collect::<Vec<_>>()
                .join("&");
            url.set_query(Some(&query));
        }
        let canonical = canonical_resource(&self.bucket, &self.object, subresources);
        let attempts = if idempotent && method != Method::DELETE {
            self.attempts.min(2)
        } else {
            1
        };
        let cancel = if method == Method::DELETE {
            CancelToken::new()
        } else {
            self.cancel.clone()
        };
        let body = axum::body::Bytes::from(body);
        // At most two full network timeout windows per operation. Quota
        // waits are independent, but each retry pays for its own body.
        let mut budget = self.timeout.saturating_mul(2);
        for attempt_index in 0..attempts {
            if attempt_index > 0 {
                let jitter = SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap_or_default()
                    .subsec_nanos()
                    % 51;
                let delay = Duration::from_millis((50 << (attempt_index - 1)) + u64::from(jitter));
                if delay >= budget {
                    return Err(Error::Storage(op));
                }
                self.runtime.block_on(async {
                    tokio::select! {
                        _ = cancel.cancelled() => Err(Error::Cancelled),
                        _ = tokio::time::sleep(delay) => Ok(()),
                    }
                })?;
                budget -= delay;
            }
            let date = self.date();
            let canonical_headers =
                canonical_oss_headers(&[("x-oss-security-token", self.session_token.as_str())])?;
            let sts = string_to_sign(
                method.as_str(),
                "",
                content_type,
                &date,
                &canonical_headers,
                &canonical,
            );
            let signature = hmac_sha1_base64(&self.secret, &sts)?;
            let auth = HeaderValue::from_str(&format!("OSS {}:{signature}", self.access_key))
                .map_err(|_| Error::Config("credentials"))?;
            let token = HeaderValue::from_str(&self.session_token)
                .map_err(|_| Error::Config("credentials"))?;
            let request = self
                .client
                .request(method.clone(), url.clone())
                .header(AUTHORIZATION, auth)
                .header(CONTENT_TYPE, content_type)
                .header(DATE, date)
                .header("x-oss-security-token", token);
            let clock = pacing::Clock::new();
            let request = match &self.limiter {
                Some(limiter) if method == Method::PUT && !body.is_empty() => request
                    .header(reqwest::header::CONTENT_LENGTH, body.len())
                    .body(clock.body(body.clone(), limiter.clone(), cancel.clone())),
                _ => request.body(body.clone()),
            };
            let timeout = budget.min(self.timeout);
            let outcome = self.runtime.block_on(clock.run(timeout, &cancel, async {
                let response = match request.send().await {
                    Ok(response) => response,
                    Err(error) => {
                        return if error.is_timeout() || error.is_connect() {
                            Attempt::Retry
                        } else {
                            Attempt::Fail(Error::Storage(op))
                        };
                    }
                };
                if !response.status().is_success() {
                    return Attempt::Fail(Error::Storage(op));
                }
                let etag = response
                    .headers()
                    .get(ETAG)
                    .and_then(|value| value.to_str().ok())
                    .map(|value| value.trim().to_owned());
                match read_limited(response, op).await {
                    Ok(body) => Attempt::Ok(HttpReply { etag, body }),
                    Err(error) => Attempt::Fail(error),
                }
            }));
            budget = budget.saturating_sub(timeout);
            match outcome {
                Attempt::Ok(reply) => return Ok(reply),
                Attempt::Fail(error) => return Err(error),
                Attempt::Retry if idempotent && attempt_index + 1 < attempts => continue,
                Attempt::Retry => return Err(Error::Storage(op)),
            }
        }
        Err(Error::Storage(op))
    }
}

async fn read_limited(mut response: reqwest::Response, op: &'static str) -> Result<Vec<u8>, Error> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_REPLY as u64)
    {
        return Err(Error::Storage(op));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Storage(op))? {
        if chunk.len() > MAX_REPLY.saturating_sub(bytes.len()) {
            return Err(Error::Storage(op));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

impl OssSession for OssHttpSession {
    fn meter_attempts(
        &mut self,
        limiter: Option<Arc<dyn RateLimiter>>,
        cancel: CancelToken,
    ) -> bool {
        self.limiter = limiter;
        self.cancel = cancel;
        true
    }

    fn put(&mut self, path: &Path, report: &mut Report<'_>) -> Result<u64, Error> {
        let mut file = File::open(path).map_err(Error::Local)?;
        let total = file.metadata().map_err(Error::Local)?.len();
        if total > 50 << 20 {
            return Err(Error::Invalid("put size"));
        }
        let mut body = Vec::with_capacity(total as usize);
        let mut buffer = vec![0u8; READ_CHUNK];
        let mut uploaded = 0u64;
        loop {
            let read = file.read(&mut buffer).map_err(Error::Local)?;
            if read == 0 {
                break;
            }
            if uploaded + read as u64 > total {
                return Err(Error::Integrity);
            }
            body.extend_from_slice(&buffer[..read]);
            uploaded += read as u64;
            report(uploaded, total)?;
        }
        if total == 0 {
            report(0, 0)?;
        }
        let sent = body.len() as u64;
        let reply = self.request(Method::PUT, &[], OCTET, body, "put", true)?;
        if reply.etag.as_deref().is_none_or(str::is_empty) {
            return Err(Error::Integrity);
        }
        Ok(sent)
    }

    fn resumable(
        &mut self,
        path: &Path,
        _threads: usize,
        report: &mut Report<'_>,
    ) -> Result<u64, Error> {
        let mut file = File::open(path).map_err(Error::Local)?;
        let size = file.metadata().map_err(Error::Local)?.len();
        if size == 0 {
            return self.put(path, report);
        }
        let part_size = part_size_for(size);
        if size.div_ceil(part_size) > MAX_PARTS {
            return Err(Error::Invalid("part count"));
        }
        let id = self.initiate()?;
        if id.is_empty() {
            return Err(Error::Invalid("upload id"));
        }
        let result = (|| {
            let mut buffer = vec![0u8; part_size as usize];
            let mut parts = Vec::new();
            let mut sent = 0u64;
            while sent < size {
                let length = part_size.min(size - sent) as usize;
                file.read_exact(&mut buffer[..length])
                    .map_err(Error::Local)?;
                let number =
                    u32::try_from(parts.len() + 1).map_err(|_| Error::Invalid("part number"))?;
                let part = self.upload_part(&id, number, &buffer[..length])?;
                if part.number != number
                    || part.size != length as u64
                    || part.etag.trim().is_empty()
                {
                    return Err(Error::Integrity);
                }
                sent += length as u64;
                parts.push(part);
                report(sent, size)?;
            }
            if file.read(&mut buffer[..1]).map_err(Error::Local)? != 0 {
                return Err(Error::Integrity);
            }
            let confirmed = self.complete(&id, &parts)?;
            if confirmed != size {
                return Err(Error::Integrity);
            }
            Ok(confirmed)
        })();
        if result.is_err() {
            let _ = self.abort(&id);
        }
        result
    }

    fn initiate(&mut self) -> Result<String, Error> {
        let reply = self.request(
            Method::POST,
            &[("uploads", "")],
            OCTET,
            Vec::new(),
            "init",
            false,
        )?;
        let body = std::str::from_utf8(&reply.body).map_err(|_| Error::Integrity)?;
        let id = xml_value(body, "UploadId").ok_or(Error::Integrity)?;
        validate_upload_id(&id)?;
        Ok(id)
    }

    fn upload_part(&mut self, id: &str, number: u32, bytes: &[u8]) -> Result<Part, Error> {
        validate_upload_id(id)?;
        if number == 0 || number > MAX_PARTS as u32 {
            return Err(Error::Invalid("part number"));
        }
        if bytes.is_empty() {
            return Err(Error::Invalid("part size"));
        }
        let number_text = number.to_string();
        let reply = self.request(
            Method::PUT,
            &[("partNumber", &number_text), ("uploadId", id)],
            OCTET,
            bytes.to_vec(),
            "part",
            true,
        )?;
        let etag = reply.etag.ok_or(Error::Integrity)?;
        if etag.trim().is_empty() {
            return Err(Error::Integrity);
        }
        Ok(Part {
            number,
            etag,
            size: bytes.len() as u64,
        })
    }

    fn complete(&mut self, id: &str, parts: &[Part]) -> Result<u64, Error> {
        validate_upload_id(id)?;
        if parts.is_empty() || parts.len() > MAX_PARTS as usize {
            return Err(Error::Invalid("parts"));
        }
        let mut xml = String::from("<CompleteMultipartUpload>");
        let mut total = 0u64;
        for (index, part) in parts.iter().enumerate() {
            let expected = u32::try_from(index + 1).map_err(|_| Error::Invalid("parts"))?;
            if part.number != expected
                || part.size == 0
                || part.etag.trim().is_empty()
                || part.etag.chars().any(char::is_control)
            {
                return Err(Error::Invalid("parts"));
            }
            total = total
                .checked_add(part.size)
                .ok_or(Error::Invalid("parts"))?;
            xml.push_str(&format!(
                "<Part><PartNumber>{}</PartNumber><ETag>{}</ETag></Part>",
                part.number,
                xml_escape(&part.etag)
            ));
        }
        xml.push_str("</CompleteMultipartUpload>");
        let reply = self.request(
            Method::POST,
            &[("uploadId", id)],
            XML,
            xml.into_bytes(),
            "complete",
            false,
        )?;
        let body = std::str::from_utf8(&reply.body).unwrap_or("");
        let etag = xml_value(body, "ETag")
            .or(reply.etag)
            .filter(|value| !value.is_empty());
        if body.contains("<Error>") || etag.is_none() {
            return Err(Error::Integrity);
        }
        Ok(total)
    }

    fn abort(&mut self, id: &str) -> Result<(), Error> {
        validate_upload_id(id)?;
        let _reply = self.request(
            Method::DELETE,
            &[("uploadId", id)],
            OCTET,
            Vec::new(),
            "abort",
            true,
        )?;
        Ok(())
    }
}

fn validate_target(config: &OssConfig, target: &Target<'_>) -> Result<Url, Error> {
    validate_bucket(target.bucket)?;
    validate_object(target.object)?;
    if target.access_key.trim().is_empty() || target.access_key.chars().any(char::is_control) {
        return Err(Error::Config("credentials"));
    }
    if target.secret.is_empty() {
        return Err(Error::Config("credentials"));
    }
    HeaderValue::from_str(&format!("OSS {}:x", target.access_key))
        .map_err(|_| Error::Config("credentials"))?;
    HeaderValue::from_str(target.session_token).map_err(|_| Error::Config("credentials"))?;
    if target.session_token.is_empty() {
        return Err(Error::Config("credentials"));
    }
    let url = Url::parse(&target.endpoint).map_err(|_| Error::Config("endpoint"))?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::Config("endpoint"));
    }
    if !matches!(url.path(), "" | "/") {
        return Err(Error::Config("endpoint path"));
    }
    let host = url
        .host_str()
        .ok_or(Error::Config("endpoint host"))?
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if !config.allows_host(target.provider, &host) {
        return Err(Error::Config("endpoint host"));
    }
    match url.scheme() {
        "https" => {}
        "http" if cfg!(test) && is_loopback_host(&host) => {}
        _ => return Err(Error::Config("endpoint scheme")),
    }
    Ok(url)
}

fn is_loopback_host(host: &str) -> bool {
    host == "localhost"
        || host
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

fn validate_bucket(bucket: &str) -> Result<(), Error> {
    if !(3..=63).contains(&bucket.len())
        || !bucket
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || !bucket.as_bytes()[0].is_ascii_alphanumeric()
        || !bucket.as_bytes()[bucket.len() - 1].is_ascii_alphanumeric()
    {
        return Err(Error::Config("bucket"));
    }
    Ok(())
}

fn validate_object(object: &str) -> Result<(), Error> {
    if object.is_empty()
        || object.len() > 1024
        || object.starts_with('/')
        || object
            .chars()
            .any(|c| c.is_control() || matches!(c, '\\' | '?' | '#'))
        || object
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return Err(Error::Config("object"));
    }
    Ok(())
}

fn validate_upload_id(id: &str) -> Result<(), Error> {
    if id.is_empty()
        || id.len() > 1024
        || !id.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+' | b'/' | b'=')
        })
    {
        return Err(Error::Integrity);
    }
    Ok(())
}

fn part_size_for(size: u64) -> u64 {
    size.div_ceil(1000).clamp(PART_MIN, PART_MAX)
}

fn percent_encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn xml_value(body: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = body.find(&open)? + open.len();
    let end = body[start..].find(&close)? + start;
    let value = body[start..end].trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Lowercase, trim and sort `x-oss-*` headers into the canonical form.
fn canonical_oss_headers(headers: &[(&str, &str)]) -> Result<String, Error> {
    let mut sorted = BTreeMap::new();
    for (name, value) in headers {
        let name = name.trim().to_ascii_lowercase();
        if !name.starts_with("x-oss-") || name.len() <= 6 || name.chars().any(char::is_whitespace) {
            return Err(Error::Config("oss header"));
        }
        let value = value.trim();
        if value.chars().any(char::is_control) {
            return Err(Error::Config("oss header"));
        }
        sorted.insert(name, value.to_owned());
    }
    let mut out = String::new();
    for (name, value) in sorted {
        out.push_str(&name);
        out.push(':');
        out.push_str(&value);
        out.push('\n');
    }
    Ok(out)
}

fn canonical_resource(bucket: &str, object: &str, subresources: &[(&str, &str)]) -> String {
    let mut resource = format!("/{bucket}/{object}");
    if !subresources.is_empty() {
        let mut sorted = subresources.to_vec();
        sorted.sort_by(|a, b| a.0.cmp(b.0));
        let parts = sorted
            .iter()
            .map(|(key, value)| {
                if value.is_empty() {
                    (*key).to_owned()
                } else {
                    format!("{key}={value}")
                }
            })
            .collect::<Vec<_>>()
            .join("&");
        resource.push('?');
        resource.push_str(&parts);
    }
    resource
}

fn string_to_sign(
    method: &str,
    content_md5: &str,
    content_type: &str,
    date: &str,
    canonical_headers: &str,
    canonical_resource: &str,
) -> String {
    format!(
        "{method}\n{content_md5}\n{content_type}\n{date}\n{canonical_headers}{canonical_resource}"
    )
}

fn hmac_sha1_base64(secret: &str, payload: &str) -> Result<String, Error> {
    if secret.is_empty() {
        return Err(Error::Config("credentials"));
    }
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret.as_bytes());
    let tag = hmac::sign(&key, payload.as_bytes());
    Ok(base64::engine::general_purpose::STANDARD.encode(tag.as_ref()))
}

#[cfg(test)]
pub(crate) fn sign_for_test(
    secret: &str,
    method: &str,
    content_type: &str,
    date: &str,
    headers: &[(&str, &str)],
    resource: &str,
) -> Result<String, Error> {
    let canonical_headers = canonical_oss_headers(headers)?;
    let sts = string_to_sign(method, "", content_type, date, &canonical_headers, resource);
    hmac_sha1_base64(secret, &sts)
}

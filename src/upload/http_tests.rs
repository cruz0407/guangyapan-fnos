use super::*;
use crate::upload::oss::{Physical, RateLimiter, StsProvider, Target};
use crate::upload::oss_http::{OssConfig, OssHttpProvider, sign_for_test};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, UNIX_EPOCH};

const ACCESS: &str = "AK-OSS-PARITY-FAKE";
const SECRET: &str = "SK-OSS-PARITY-FAKE-SECRET";
const TOKEN: &str = "STS-OSS-PARITY-FAKE-TOKEN";
const BUCKET: &str = "test-bucket";
const OBJECT: &str = "objects/obj-1.bin";
const FIXED_SECONDS: u64 = 1_766_361_600;
const FIXED_DATE: &str = "Mon, 22 Dec 2025 00:00:00 GMT";
// Independent vectors from Python 3.12 hmac/hashlib/base64 for the exact
// string-to-sign documented in src/upload/README.md.
const PUT_SIGNATURE: &str = "uDtzEy9+wrEl94heMugaCA+diF4=";
const COMPLETE_SIGNATURE: &str = "HP3a2OriZDVHfM4VAwdRKBt8Pyw=";
const MULTI_HEADER_SIGNATURE: &str = "nV/j9ZsID0kQ9jZYybK4zALqvOc=";

#[derive(Clone)]
struct MockRequest {
    method: String,
    path: String,
    query: BTreeMap<String, String>,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

#[derive(Default, Clone)]
struct MockUpload {
    parts: BTreeMap<u32, (String, Vec<u8>)>,
    completed: bool,
}

#[derive(Default)]
struct MockState {
    requests: Vec<MockRequest>,
    upload_seq: u32,
    uploads: HashMap<String, MockUpload>,
    objects: HashMap<String, Vec<u8>>,
    aborted: Vec<String>,
    fail_part: Option<u32>,
    fail_abort: bool,
    no_etag_on_put: bool,
    no_etag_on_part: bool,
    complete_without_etag: bool,
    delay_first_put: Option<Duration>,
    delay_first_init: Option<Duration>,
    put_seen: usize,
    init_seen: usize,
}

struct MockOss {
    addr: SocketAddr,
    state: Arc<Mutex<MockState>>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl MockOss {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let state = Arc::new(Mutex::new(MockState::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_state = state.clone();
        let thread_stop = stop.clone();
        let handle = std::thread::spawn(move || {
            while !thread_stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let state = thread_state.clone();
                        std::thread::spawn(move || {
                            let _ = handle_connection(stream, state);
                        });
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            addr,
            state,
            stop,
            handle: Some(handle),
        }
    }

    fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn with_state<T>(&self, f: impl FnOnce(&mut MockState) -> T) -> T {
        f(&mut self.state.lock().unwrap())
    }
}

impl Drop for MockOss {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn parse_query(raw: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    if raw.is_empty() {
        return map;
    }
    for pair in raw.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(key.to_owned(), value.to_owned());
    }
    map
}

fn handle_connection(stream: TcpStream, state: Arc<Mutex<MockState>>) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Ok(());
    }
    let parts: Vec<&str> = line.trim_end().split(' ').collect();
    if parts.len() < 3 {
        return Ok(());
    }
    let method = parts[0].to_owned();
    let target = parts[1].to_owned();
    let mut headers = HashMap::new();
    loop {
        let mut header_line = String::new();
        if reader.read_line(&mut header_line)? == 0 {
            break;
        }
        let header_line = header_line.trim_end_matches(['\r', '\n']);
        if header_line.is_empty() {
            break;
        }
        if let Some((name, value)) = header_line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    let length = headers
        .get("content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; length];
    if length > 0 {
        reader.read_exact(&mut body)?;
    }
    let (path, query_raw) = target
        .split_once('?')
        .map_or((target.as_str(), ""), |(path, query)| (path, query));
    let query = parse_query(query_raw);
    let request = MockRequest {
        method: method.clone(),
        path: path.to_owned(),
        query: query.clone(),
        headers: headers.clone(),
        body: body.clone(),
    };
    let delay = {
        let mut state = state.lock().unwrap();
        state.requests.push(request);
        if method == "PUT" && query.is_empty() {
            state.put_seen += 1;
            if state.put_seen == 1 {
                state.delay_first_put
            } else {
                None
            }
        } else if method == "POST" && query.contains_key("uploads") {
            state.init_seen += 1;
            if state.init_seen == 1 {
                state.delay_first_init
            } else {
                None
            }
        } else {
            None
        }
    };
    if let Some(delay) = delay {
        std::thread::sleep(delay);
    }
    let (status, extra_headers, payload) = {
        let mut state = state.lock().unwrap();
        state.respond(&method, path, &query, &headers, &body)
    };
    write_response(&mut writer, status, &extra_headers, &payload)
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    headers: &[(String, String)],
    payload: &[u8],
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "Status",
    };
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nConnection: close\r\nContent-Length: {}\r\n",
        payload.len()
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    if status != 204 {
        stream.write_all(payload)?;
    }
    stream.flush()
}

impl MockState {
    fn respond(
        &mut self,
        method: &str,
        path: &str,
        query: &BTreeMap<String, String>,
        _headers: &HashMap<String, String>,
        body: &[u8],
    ) -> (u16, Vec<(String, String)>, Vec<u8>) {
        let key = path.trim_start_matches('/').to_owned();
        if method == "POST" && query.contains_key("uploads") {
            self.upload_seq += 1;
            let id = format!("upload-{}", self.upload_seq);
            self.uploads.insert(id.clone(), MockUpload::default());
            let xml = format!(
                "<InitiateMultipartUploadResult><Bucket>{BUCKET}</Bucket><Key>{key}</Key><UploadId>{id}</UploadId></InitiateMultipartUploadResult>"
            );
            return (
                200,
                vec![("Content-Type".into(), "application/xml".into())],
                xml.into_bytes(),
            );
        }
        if method == "PUT" && query.contains_key("uploadId") && query.contains_key("partNumber") {
            let id = query.get("uploadId").cloned().unwrap_or_default();
            let number = query
                .get("partNumber")
                .and_then(|value| value.parse::<u32>().ok())
                .unwrap_or(0);
            if self.fail_part == Some(number) {
                return (500, Vec::new(), b"<Error>PartFail</Error>".to_vec());
            }
            let etag = format!("\"etag-{number}-{}\"", body.len());
            if let Some(upload) = self.uploads.get_mut(&id) {
                upload.parts.insert(number, (etag.clone(), body.to_vec()));
            }
            if self.no_etag_on_part {
                return (200, Vec::new(), Vec::new());
            }
            return (200, vec![("ETag".into(), etag)], Vec::new());
        }
        if method == "POST" && query.contains_key("uploadId") {
            let id = query.get("uploadId").cloned().unwrap_or_default();
            let Some(upload) = self.uploads.get(&id).cloned() else {
                return (404, Vec::new(), b"<Error>NoUpload</Error>".to_vec());
            };
            let text = String::from_utf8_lossy(body);
            if text.matches("<Part>").count() != upload.parts.len() {
                return (400, Vec::new(), b"<Error>PartListMismatch</Error>".to_vec());
            }
            for (number, (etag, _)) in &upload.parts {
                let node =
                    format!("<Part><PartNumber>{number}</PartNumber><ETag>{etag}</ETag></Part>");
                if !text.contains(&node) {
                    return (400, Vec::new(), b"<Error>EtagMismatch</Error>".to_vec());
                }
            }
            let mut assembled = Vec::new();
            for (_, bytes) in upload.parts.values() {
                assembled.extend_from_slice(bytes);
            }
            self.objects.insert(key, assembled);
            if let Some(upload) = self.uploads.get_mut(&id) {
                upload.completed = true;
            }
            if self.complete_without_etag {
                return (
                    200,
                    Vec::new(),
                    b"<CompleteMultipartUploadResult></CompleteMultipartUploadResult>".to_vec(),
                );
            }
            return (
                200,
                vec![("Content-Type".into(), "application/xml".into())],
                b"<CompleteMultipartUploadResult><ETag>\"assembled\"</ETag></CompleteMultipartUploadResult>".to_vec(),
            );
        }
        if method == "DELETE" && query.contains_key("uploadId") {
            if self.fail_abort {
                return (500, Vec::new(), b"<Error>AbortFail</Error>".to_vec());
            }
            let id = query.get("uploadId").cloned().unwrap_or_default();
            self.aborted.push(id.clone());
            if let Some(upload) = self.uploads.get_mut(&id) {
                upload.parts.clear();
            }
            return (204, Vec::new(), Vec::new());
        }
        if method == "PUT" && query.is_empty() {
            let etag = format!("\"put-{}\"", body.len());
            self.objects.insert(key, body.to_vec());
            if self.no_etag_on_put {
                return (200, Vec::new(), Vec::new());
            }
            return (200, vec![("ETag".into(), etag)], Vec::new());
        }
        (404, Vec::new(), b"<Error>Unsupported</Error>".to_vec())
    }
}

fn target(endpoint: &str) -> Target<'_> {
    Target {
        endpoint: endpoint.to_owned(),
        provider: Some(1),
        bucket: BUCKET,
        object: OBJECT,
        access_key: ACCESS,
        secret: SECRET,
        session_token: TOKEN,
    }
}

fn make_provider() -> OssHttpProvider {
    OssHttpProvider::new(OssConfig::new(["127.0.0.1"]).unwrap())
}

fn fixed_config() -> OssConfig {
    OssConfig::new(["127.0.0.1"])
        .unwrap()
        .with_fixed_time(UNIX_EPOCH + Duration::from_secs(FIXED_SECONDS))
}

struct TestCloud {
    token: Value,
    flash: Value,
    polls: Mutex<Vec<Value>>,
    default_poll: Value,
    calls: Mutex<Vec<&'static str>>,
}

impl TestCloud {
    fn new(mock: &MockOss) -> Self {
        Self {
            token: json!({
                "code": 0,
                "data": {
                    "taskId": "task-1",
                    "provider": 1,
                    "creds": {
                        "accessKeyID": ACCESS,
                        "secretAccessKey": SECRET,
                        "sessionToken": TOKEN
                    },
                    "bucketName": BUCKET,
                    "endPoint": "oss.example.invalid",
                    "fullEndPoint": mock.url(),
                    "objectPath": OBJECT
                }
            }),
            flash: json!({"code": 0, "data": {"canFlashUpload": false}}),
            polls: Mutex::new(Vec::new()),
            default_poll: json!({"code": 0, "data": {"fileId": "file-http", "fileSize": 0}}),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn call_count(&self, name: &str) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|call| **call == name)
            .count()
    }
}

impl UploadCloud for TestCloud {
    type Error = ();
    async fn wait_before_poll(&self) {}
    async fn upload_token(&self, _: &str, _: &str, _: u64, _: &str) -> Result<Value, ()> {
        self.calls.lock().unwrap().push("token");
        Ok(self.token.clone())
    }
    async fn check_flash(&self, _: &str, _: &str, _: &str) -> Result<Value, ()> {
        self.calls.lock().unwrap().push("flash");
        Ok(self.flash.clone())
    }
    async fn uploaded_file(&self, _: &str) -> Result<Value, ()> {
        self.calls.lock().unwrap().push("poll");
        let mut polls = self.polls.lock().unwrap();
        if polls.is_empty() {
            Ok(self.default_poll.clone())
        } else {
            Ok(polls.remove(0))
        }
    }
}

struct ScriptedLimiter {
    calls: Mutex<Vec<usize>>,
    cancel_on: Option<usize>,
}

impl ScriptedLimiter {
    fn new(cancel_on: Option<usize>) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            cancel_on,
        }
    }
}

impl RateLimiter for ScriptedLimiter {
    fn active(&self) -> bool {
        true
    }
    fn consume(&self, bytes: usize, cancel: &CancelToken) -> bool {
        let mut calls = self.calls.lock().unwrap();
        calls.push(bytes);
        if self.cancel_on == Some(calls.len()) {
            cancel.cancel();
            return false;
        }
        true
    }
}

fn write_file(path: &Path, size: usize) -> Vec<u8> {
    let bytes: Vec<u8> = (0..size).map(|index| (index % 251) as u8).collect();
    std::fs::write(path, &bytes).unwrap();
    bytes
}

fn assert_signed_request(request: &MockRequest) {
    let authorization = request.headers.get("authorization").unwrap();
    assert!(authorization.starts_with(&format!("OSS {ACCESS}:")));
    assert_eq!(request.headers.get("x-oss-security-token").unwrap(), TOKEN);
    assert!(httpdate::parse_http_date(request.headers.get("date").unwrap()).is_ok());
}

#[test]
fn independent_signature_vectors_and_canonical_headers() {
    let put = sign_for_test(
        SECRET,
        "PUT",
        "application/octet-stream",
        FIXED_DATE,
        &[("x-oss-security-token", TOKEN)],
        "/test-bucket/objects/obj-1.bin",
    )
    .unwrap();
    assert_eq!(put, PUT_SIGNATURE);

    let complete = sign_for_test(
        SECRET,
        "POST",
        "application/xml",
        FIXED_DATE,
        &[("x-oss-security-token", TOKEN)],
        "/test-bucket/objects/obj-1.bin?uploadId=upload-1",
    )
    .unwrap();
    assert_eq!(complete, COMPLETE_SIGNATURE);

    let sorted = sign_for_test(
        SECRET,
        "PUT",
        "application/octet-stream",
        FIXED_DATE,
        &[
            ("x-oss-security-token", TOKEN),
            ("x-oss-forbid-overwrite", "true"),
        ],
        "/bucket/path/file.txt?partNumber=2&uploadId=abc",
    )
    .unwrap();
    assert_eq!(sorted, MULTI_HEADER_SIGNATURE);
}

#[test]
fn live_signed_put_matches_independent_vector_and_uses_cname_path() {
    let mock = MockOss::start();
    let provider = OssHttpProvider::new(fixed_config());
    let mut session = provider.session(target(&mock.url())).unwrap();
    let file = tempfile::NamedTempFile::new().unwrap();
    let mut report = |uploaded: u64, total: u64| -> Result<(), UploadError> {
        assert_eq!(uploaded, total);
        Ok(())
    };
    assert_eq!(session.put(file.path(), &mut report).unwrap(), 0);
    let requests = mock.with_state(|state| state.requests.clone());
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.method, "PUT");
    assert_eq!(request.path, "/objects/obj-1.bin");
    assert_eq!(request.headers.get("date").unwrap(), FIXED_DATE);
    assert_eq!(
        request.headers.get("authorization").unwrap(),
        &format!("OSS {ACCESS}:{PUT_SIGNATURE}")
    );
    assert_signed_request(request);
}

#[test]
fn live_complete_signature_matches_independent_vector() {
    let mock = MockOss::start();
    let provider = OssHttpProvider::new(fixed_config());
    let mut session = provider.session(target(&mock.url())).unwrap();
    let upload_id = session.initiate().unwrap();
    assert_eq!(upload_id, "upload-1");
    let part = session.upload_part(&upload_id, 1, b"abc").unwrap();
    assert_eq!(part.number, 1);
    assert_eq!(part.size, 3);
    assert_eq!(part.etag, "\"etag-1-3\"");
    assert_eq!(session.complete(&upload_id, &[part]).unwrap(), 3);
    let requests = mock.with_state(|state| state.requests.clone());
    let complete = requests
        .iter()
        .find(|request| request.method == "POST" && request.query.contains_key("uploadId"))
        .unwrap();
    assert_eq!(
        complete.headers.get("authorization").unwrap(),
        &format!("OSS {ACCESS}:{COMPLETE_SIGNATURE}")
    );
    assert_eq!(
        mock.with_state(|state| state.objects.get(OBJECT).cloned())
            .unwrap(),
        b"abc".to_vec()
    );
}

#[test]
fn default_config_accepts_official_provider_endpoints_without_user_config() {
    let default_config = OssConfig::new(Vec::<String>::new()).unwrap();
    for (provider, endpoint) in [
        (Some(1), "https://bucket.oss-cn-hangzhou.aliyuncs.com"),
        (Some(1), "https://oss-cn-hangzhou.aliyuncs.com"),
        (Some(1), "https://oss.guangyapan.com"),
        (Some(2), "https://bucket.cos.ap-shanghai.myqcloud.com"),
        (Some(3), "https://bucket.obs.cn-north-4.myhuaweicloud.com"),
        (Some(3), "https://hw.guangyapan.com"),
        (Some(4), "https://bucket.tos-cn-beijing.volces.com"),
        (None, "https://bucket.oss-cn-beijing.aliyuncs.com"),
    ] {
        let provider_http = OssHttpProvider::new(default_config.clone());
        let case = Target {
            provider,
            ..target(endpoint)
        };
        assert!(
            provider_http.session(case).is_ok(),
            "provider={provider:?} endpoint={endpoint}"
        );
    }
}

#[tokio::test]
async fn config_and_endpoint_failures_are_explicit_without_requests() {
    // D40: an empty override list is the default official provider allowlist,
    // so no user configuration is required for real uploads.
    let default_config = OssConfig::new(Vec::<String>::new()).unwrap();
    for bad in [
        "https://evil.example",
        "https://myqcloud.com.evil.example",
        "https://evilaliyuncs.com",
        "https://169.254.169.254",
    ] {
        let provider_http = OssHttpProvider::new(default_config.clone());
        let error = provider_http.session(target(bad)).err().unwrap();
        assert_eq!(
            error.to_string(),
            UploadError::Config("endpoint host").to_string()
        );
    }
    assert!(matches!(
        OssConfig::new(["https://oss.example.invalid"]),
        Err(UploadError::Config("allowed hosts"))
    ));
    let provider = OssHttpProvider::new(OssConfig::new(["allowed.example"]).unwrap());
    let cases = [
        (
            target("https://evil.example"),
            UploadError::Config("endpoint host"),
        ),
        (
            target("http://allowed.example"),
            UploadError::Config("endpoint scheme"),
        ),
        (
            target("https://allowed.example/path"),
            UploadError::Config("endpoint path"),
        ),
        (
            Target {
                access_key: "",
                ..target("https://allowed.example")
            },
            UploadError::Config("credentials"),
        ),
        (
            Target {
                session_token: "bad\nvalue",
                ..target("https://allowed.example")
            },
            UploadError::Config("credentials"),
        ),
        (
            Target {
                bucket: "Bad_Bucket",
                ..target("https://allowed.example")
            },
            UploadError::Config("bucket"),
        ),
        (
            Target {
                object: "objects/../escape",
                ..target("https://allowed.example")
            },
            UploadError::Config("object"),
        ),
    ];
    for (case, expected) in cases {
        let error = provider.session(case).err().unwrap();
        assert_eq!(error.to_string(), expected.to_string());
        assert!(!format!("{error:?}").contains(SECRET));
    }
    let mock = MockOss::start();
    let cloud = TestCloud {
        token: json!({
            "code": 0,
            "data": {
                "taskId": "task-1",
                "provider": 1,
                "bucketName": BUCKET,
                "endPoint": "127.0.0.1",
                "fullEndPoint": mock.url(),
                "objectPath": OBJECT
            }
        }),
        flash: json!({"code": 0, "data": {"canFlashUpload": false}}),
        polls: Mutex::new(Vec::new()),
        default_poll: json!({"code": 0, "data": {"fileId": "file-http"}}),
        calls: Mutex::new(Vec::new()),
    };
    let file = tempfile::NamedTempFile::new().unwrap();
    let result = upload_file(
        &cloud,
        file.path(),
        "",
        None,
        &CancelToken::new(),
        Some(Physical {
            provider: Arc::new(make_provider()),
            limiter: None,
        }),
        |_| {},
    )
    .await;
    assert!(matches!(result, Err(UploadError::Invalid("accessKeyID"))));
    assert!(mock.with_state(|state| state.requests.is_empty()));
    assert_eq!(cloud.call_count("poll"), 0);
}

#[test]
fn wire_grants_share_aggregate_and_exclude_quota_from_request_timeout() {
    for slots in [2, 8] {
        let rate = slots * 100 * 1024;
        let limiter = crate::upload::wiring::shared_rate_limiter(Arc::new(move || rate));
        let start = std::time::Instant::now();
        let workers: Vec<_> = (0..slots)
            .map(|i| {
                let limiter = limiter.clone();
                std::thread::spawn(move || {
                    let mock = MockOss::start();
                    let cloud = TestCloud::new(&mock);
                    let config = OssConfig::new(["127.0.0.1"])
                        .unwrap()
                        .with_timeout(Duration::from_millis(450))
                        .with_attempts(1);
                    let physical = Physical {
                        provider: Arc::new(OssHttpProvider::new(config)),
                        limiter: Some(limiter),
                    };
                    let file = tempfile::NamedTempFile::new().unwrap();
                    let size = (99 + i % 3) * 1024;
                    let bytes = write_file(file.path(), size as usize);
                    physical
                        .send(
                            &cloud.token["data"],
                            file.path(),
                            size,
                            &CancelToken::new(),
                            &mut |_| {},
                        )
                        .unwrap();
                    assert_eq!(
                        mock.with_state(|s| s.objects.get(OBJECT).cloned()).unwrap(),
                        bytes
                    );
                    (size, start.elapsed())
                })
            })
            .collect();
        let results: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
        let elapsed = start.elapsed().as_secs_f64();
        let bytes: u64 = results.iter().map(|r| r.0).sum();
        eprintln!("slots={slots} bytes={bytes} rate={rate} elapsed={elapsed} results={results:?}");
        assert!(bytes as f64 <= rate as f64 * (elapsed + 0.25));
        assert!(elapsed < 5.0);
    }
}

#[test]
#[ignore = "one-minute shared wire and useful upload rate probe"]
fn sustained_wire_rate_with_timeout_and_mixed_sizes() {
    const RATE: u64 = 200 * 1024;
    let limiter = crate::upload::wiring::shared_rate_limiter(Arc::new(|| RATE));
    let start = Instant::now();
    let workers: Vec<_> = (0..8)
        .map(|i| {
            let limiter = limiter.clone();
            std::thread::spawn(move || {
                let mock = MockOss::start();
                if i == 0 {
                    mock.with_state(|s| s.delay_first_put = Some(Duration::from_secs(2)));
                }
                let cloud = TestCloud::new(&mock);
                let config = OssConfig::new(["127.0.0.1"])
                    .unwrap()
                    .with_timeout(Duration::from_millis(600))
                    .with_attempts(2);
                let physical = Physical {
                    provider: Arc::new(OssHttpProvider::new(config)),
                    limiter: Some(limiter),
                };
                let file = tempfile::NamedTempFile::new().unwrap();
                let mut useful = 0;
                let mut max_gap = Duration::ZERO;
                let mut last = start;
                for round in 0..16 {
                    let size = (99 + (i + round) % 3) * 1024;
                    write_file(file.path(), size);
                    physical
                        .send(
                            &cloud.token["data"],
                            file.path(),
                            size as u64,
                            &CancelToken::new(),
                            &mut |_| {},
                        )
                        .unwrap();
                    max_gap = max_gap.max(last.elapsed());
                    last = Instant::now();
                    useful += size;
                }
                let wire = mock.with_state(|s| {
                    s.requests
                        .iter()
                        .filter(|r| r.method == "PUT")
                        .map(|r| r.body.len())
                        .sum::<usize>()
                });
                (wire, useful, max_gap)
            })
        })
        .collect();
    let results: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
    let elapsed = start.elapsed().as_secs_f64();
    let wire: usize = results.iter().map(|r| r.0).sum();
    let useful: usize = results.iter().map(|r| r.1).sum();
    let gap = results.iter().map(|r| r.2).max().unwrap();
    eprintln!("elapsed={elapsed:.3} wire={wire} useful={useful} max_completion_gap={gap:?}");
    assert_eq!(wire - useful, 99 * 1024);
    assert!(wire as f64 <= RATE as f64 * (elapsed + 0.25));
    assert!(gap < Duration::from_secs(15));
}

#[test]
fn each_attempt_including_small_put_spends_upload_credit() {
    for kib in [99, 100, 101] {
        let mock = MockOss::start();
        if kib == 99 {
            mock.with_state(|s| s.delay_first_put = Some(Duration::from_millis(900)));
        }
        let cloud = TestCloud::new(&mock);
        let config = OssConfig::new(["127.0.0.1"])
            .unwrap()
            .with_timeout(Duration::from_millis(300))
            .with_attempts(2);
        let limiter = Arc::new(ScriptedLimiter::new(None));
        let physical = Physical {
            provider: Arc::new(OssHttpProvider::new(config)),
            limiter: Some(limiter.clone()),
        };
        let file = tempfile::NamedTempFile::new().unwrap();
        write_file(file.path(), kib * 1024);
        physical
            .send(
                &cloud.token["data"],
                file.path(),
                (kib * 1024) as u64,
                &CancelToken::new(),
                &mut |_| {},
            )
            .unwrap();
        let charged: usize = limiter.calls.lock().unwrap().iter().sum();
        assert_eq!(charged, kib * 1024 * if kib == 99 { 2 } else { 1 });
    }
}

#[test]
fn unlimited_put_rechecks_rate_inside_body_and_releases_on_zero() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mock = MockOss::start();
    let cloud = TestCloud::new(&mock);
    let calls = Arc::new(AtomicUsize::new(0));
    let read = calls.clone();
    let limiter = crate::upload::wiring::shared_rate_limiter(Arc::new(move || {
        match read.fetch_add(1, Ordering::SeqCst) {
            0..=1 => 0,
            2..=7 => 1024,
            _ => 0,
        }
    }));
    let physical = Physical {
        provider: Arc::new(make_provider()),
        limiter: Some(limiter),
    };
    let file = tempfile::NamedTempFile::new().unwrap();
    let body = write_file(file.path(), 1 << 20);
    let start = std::time::Instant::now();
    physical
        .send(
            &cloud.token["data"],
            file.path(),
            body.len() as u64,
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap();
    assert!(calls.load(Ordering::SeqCst) > 8);
    assert!(start.elapsed() < Duration::from_secs(4));
    assert_eq!(
        mock.with_state(|s| s.objects.get(OBJECT).cloned()).unwrap(),
        body
    );
}

#[test]
fn direct_put_timeout_retries_bounded_and_requires_etag() {
    let mock = MockOss::start();
    mock.with_state(|state| state.delay_first_put = Some(Duration::from_millis(1000)));
    let config = OssConfig::new(["127.0.0.1"])
        .unwrap()
        .with_timeout(Duration::from_millis(300))
        .with_attempts(2);
    let provider = OssHttpProvider::new(config);
    let mut session = provider.session(target(&mock.url())).unwrap();
    let mut report = |_: u64, _: u64| Ok(());
    assert!(
        matches!(session.put(Path::new("unused"), &mut report), Err(UploadError::Local(error)) if error.kind() == std::io::ErrorKind::NotFound)
    );
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), b"retry-me").unwrap();
    assert_eq!(session.put(file.path(), &mut report).unwrap(), 8);
    let puts = mock.with_state(|state| {
        state
            .requests
            .iter()
            .filter(|request| request.method == "PUT" && request.query.is_empty())
            .count()
    });
    assert_eq!(puts, 2);

    let mock_no_etag = MockOss::start();
    mock_no_etag.with_state(|state| state.no_etag_on_put = true);
    let provider = make_provider();
    let mut session = provider.session(target(&mock_no_etag.url())).unwrap();
    assert!(matches!(
        session.put(file.path(), &mut report),
        Err(UploadError::Integrity)
    ));
}

#[tokio::test]
async fn multipart_through_physical_has_ordered_parts_etags_limiter_and_bytes() {
    let mock = MockOss::start();
    let cloud = TestCloud::new(&mock);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("multipart.bin");
    let original = write_file(&path, 2 * 1024 * 1024 + 123);
    let limiter = Arc::new(ScriptedLimiter::new(None));
    let events = Arc::new(Mutex::new(Vec::new()));
    let record = events.clone();
    let result = upload_file(
        &cloud,
        &path,
        "",
        None,
        &CancelToken::new(),
        Some(Physical {
            provider: Arc::new(make_provider()),
            limiter: Some(limiter.clone()),
        }),
        move |event| record.lock().unwrap().push(event),
    )
    .await
    .unwrap();
    assert_eq!(result["fileId"], "file-http");
    let calls = limiter.calls.lock().unwrap().clone();
    assert_eq!(calls, vec![1024 * 1024, 1024 * 1024, 123]);
    let requests = mock.with_state(|state| state.requests.clone());
    for request in &requests {
        assert_signed_request(request);
    }
    let uploads = requests
        .iter()
        .filter(|request| request.method == "POST" && request.query.contains_key("uploads"))
        .count();
    assert_eq!(uploads, 1);
    let parts: Vec<&MockRequest> = requests
        .iter()
        .filter(|request| {
            request.method == "PUT"
                && request.query.contains_key("uploadId")
                && request.query.contains_key("partNumber")
        })
        .collect();
    assert_eq!(parts.len(), 3);
    let sizes: Vec<usize> = parts.iter().map(|request| request.body.len()).collect();
    assert_eq!(sizes, vec![1024 * 1024, 1024 * 1024, 123]);
    let numbers: Vec<&str> = parts
        .iter()
        .map(|request| request.query.get("partNumber").unwrap().as_str())
        .collect();
    assert_eq!(numbers, vec!["1", "2", "3"]);
    let complete = requests
        .iter()
        .find(|request| request.method == "POST" && request.query.contains_key("uploadId"))
        .unwrap();
    assert_eq!(
        complete.headers.get("content-type").unwrap(),
        "application/xml"
    );
    let complete_body = String::from_utf8_lossy(&complete.body);
    assert!(complete_body.contains("<PartNumber>1</PartNumber><ETag>\"etag-1-1048576\"</ETag>"));
    assert!(complete_body.contains("<PartNumber>2</PartNumber><ETag>\"etag-2-1048576\"</ETag>"));
    assert!(complete_body.contains("<PartNumber>3</PartNumber><ETag>\"etag-3-123\"</ETag>"));
    assert_eq!(
        mock.with_state(|state| state.objects.get(OBJECT).cloned())
            .unwrap(),
        original
    );
    assert_eq!(cloud.call_count("poll"), 1);
    let recorded = events.lock().unwrap();
    assert!(matches!(recorded.last(), Some(Progress::Verifying)));
    assert!(
        recorded
            .iter()
            .any(|event| matches!(event, Progress::Uploading { percent: 100, .. }))
    );
}

struct FlashOrderingCloud {
    events: Arc<Mutex<Vec<Progress>>>,
    poll_saw_flash_hit: Arc<Mutex<Vec<bool>>>,
}

impl UploadCloud for FlashOrderingCloud {
    type Error = ();
    async fn wait_before_poll(&self) {}
    async fn upload_token(&self, _: &str, _: &str, _: u64, _: &str) -> Result<Value, ()> {
        Ok(json!({"code": 0, "data": {"taskId": "flash-1", "provider": 0}}))
    }
    async fn check_flash(&self, _: &str, _: &str, _: &str) -> Result<Value, ()> {
        Ok(json!({"code": 0, "data": {"canFlashUpload": true}}))
    }
    async fn uploaded_file(&self, _: &str) -> Result<Value, ()> {
        let already_hit = self
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(event, Progress::FlashHit));
        self.poll_saw_flash_hit.lock().unwrap().push(already_hit);
        Ok(json!({"code": 0, "data": {"fileId": "flash-file-1"}}))
    }
}

#[tokio::test]
async fn flash_completion_event_only_after_poll_confirmation() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let poll_saw_flash_hit = Arc::new(Mutex::new(Vec::new()));
    let cloud = FlashOrderingCloud {
        events: events.clone(),
        poll_saw_flash_hit: poll_saw_flash_hit.clone(),
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("flash.bin");
    write_file(&path, 128);
    let record = events.clone();
    let result = upload_flash(&cloud, &path, "", None, &CancelToken::new(), move |event| {
        record.lock().unwrap().push(event)
    })
    .await
    .unwrap();
    assert_eq!(result["fileId"], "flash-file-1");
    assert_eq!(*poll_saw_flash_hit.lock().unwrap(), vec![false]);
    assert!(matches!(
        events.lock().unwrap().last(),
        Some(Progress::FlashHit)
    ));
}

#[tokio::test]
async fn empty_file_put_reports_no_uploading_event_and_stores_empty_object() {
    let mock = MockOss::start();
    let cloud = TestCloud::new(&mock);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.bin");
    std::fs::write(&path, b"").unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let record = events.clone();
    let result = upload_file(
        &cloud,
        &path,
        "",
        None,
        &CancelToken::new(),
        Some(Physical {
            provider: Arc::new(make_provider()),
            limiter: None,
        }),
        move |event| record.lock().unwrap().push(event),
    )
    .await
    .unwrap();
    assert_eq!(result["fileId"], "file-http");
    assert_eq!(
        mock.with_state(|state| state.objects.get(OBJECT).cloned())
            .unwrap(),
        Vec::<u8>::new()
    );
    let recorded = events.lock().unwrap();
    assert!(
        !recorded
            .iter()
            .any(|event| matches!(event, Progress::Uploading { .. }))
    );
    assert!(matches!(recorded.last(), Some(Progress::Verifying)));
    assert_eq!(cloud.call_count("poll"), 1);
}

#[tokio::test]
async fn cancellation_and_part_failure_abort_without_completion_or_poll() {
    for (cancel_on, fail_part, fail_abort) in [
        (Some(2), None, false),
        (None, Some(2), false),
        (None, Some(2), true),
        (None, Some(1), false),
    ] {
        let mock = MockOss::start();
        mock.with_state(|state| {
            state.fail_part = fail_part;
            state.fail_abort = fail_abort;
        });
        let cloud = TestCloud::new(&mock);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("abort.bin");
        write_file(&path, 2 * 1024 * 1024 + 10);
        let limiter = Arc::new(ScriptedLimiter::new(cancel_on));
        let result = upload_file(
            &cloud,
            &path,
            "",
            None,
            &CancelToken::new(),
            Some(Physical {
                provider: Arc::new(make_provider()),
                limiter: Some(limiter),
            }),
            |_| {},
        )
        .await;
        if cancel_on.is_some() {
            assert!(
                matches!(result, Err(UploadError::Cancelled)),
                "result={result:?}"
            );
        } else {
            assert!(
                matches!(result, Err(UploadError::Storage("part"))),
                "result={result:?}"
            );
        }
        let requests = mock.with_state(|state| state.requests.clone());
        assert!(requests.iter().any(|request| request.method == "DELETE"));
        assert!(
            !requests
                .iter()
                .any(|request| request.method == "POST" && request.query.contains_key("uploadId"))
        );
        let expected_aborted = usize::from(!fail_abort);
        assert!(mock.with_state(
            |state| state.aborted.len() == expected_aborted && state.objects.is_empty()
        ));
        assert_eq!(cloud.call_count("poll"), 0);
    }
}

#[tokio::test]
async fn missing_etag_on_part_or_complete_is_integrity_not_success() {
    for no_part_etag in [true, false] {
        let mock = MockOss::start();
        mock.with_state(|state| {
            if no_part_etag {
                state.no_etag_on_part = true;
            } else {
                state.complete_without_etag = true;
            }
        });
        let cloud = TestCloud::new(&mock);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("etag.bin");
        write_file(&path, 1024 * 1024 + 5);
        let result = upload_file(
            &cloud,
            &path,
            "",
            None,
            &CancelToken::new(),
            Some(Physical {
                provider: Arc::new(make_provider()),
                limiter: Some(Arc::new(ScriptedLimiter::new(None))),
            }),
            |_| {},
        )
        .await;
        assert!(matches!(result, Err(UploadError::Integrity)));
        assert_eq!(cloud.call_count("poll"), 0);
        let requests = mock.with_state(|state| state.requests.clone());
        assert!(requests.iter().any(|request| request.method == "DELETE"));
    }
}

#[tokio::test]
async fn poll_147_retries_after_flash_error_then_returns_file_id() {
    let mock = MockOss::start();
    let mut cloud = TestCloud::new(&mock);
    cloud.flash = json!({"code": 500, "data": {}});
    cloud
        .polls
        .lock()
        .unwrap()
        .push(json!({"code": 147, "data": {}}));
    cloud
        .polls
        .lock()
        .unwrap()
        .push(json!({"code": 0, "data": {"fileId": "after-147"}}));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("poll.bin");
    let original = write_file(&path, 1024);
    let result = upload_file(
        &cloud,
        &path,
        "",
        None,
        &CancelToken::new(),
        Some(Physical {
            provider: Arc::new(make_provider()),
            limiter: None,
        }),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(result["fileId"], "after-147");
    assert_eq!(cloud.call_count("poll"), 2);
    assert_eq!(
        mock.with_state(|state| state.objects.get(OBJECT).cloned())
            .unwrap(),
        original
    );
}

#[test]
fn initiate_timeout_is_not_retried() {
    let mock = MockOss::start();
    mock.with_state(|state| state.delay_first_init = Some(Duration::from_millis(1000)));
    let config = OssConfig::new(["127.0.0.1"])
        .unwrap()
        .with_timeout(Duration::from_millis(300))
        .with_attempts(3);
    let provider = OssHttpProvider::new(config);
    let mut session = provider.session(target(&mock.url())).unwrap();
    assert!(matches!(
        session.initiate(),
        Err(UploadError::Storage("init"))
    ));
    let count_inits = || {
        mock.with_state(|state| {
            state
                .requests
                .iter()
                .filter(|request| request.method == "POST" && request.query.contains_key("uploads"))
                .count()
        })
    };
    let deadline = Instant::now() + Duration::from_secs(2);
    while count_inits() == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(count_inits(), 1);
}

#[tokio::test]
async fn instant_156_never_touches_oss_and_poll_timeout_never_fakes_completion() {
    let mock = MockOss::start();
    let mut cloud = TestCloud::new(&mock);
    cloud.token = json!({"code": 156, "data": {"fileId": "instant-1"}});
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("instant.bin");
    write_file(&path, 64);
    let events = Arc::new(Mutex::new(Vec::new()));
    let record = events.clone();
    let result = upload_file(
        &cloud,
        &path,
        "",
        None,
        &CancelToken::new(),
        Some(Physical {
            provider: Arc::new(make_provider()),
            limiter: None,
        }),
        move |event| record.lock().unwrap().push(event),
    )
    .await
    .unwrap();
    assert_eq!(result, json!({"fileId": "instant-1", "instant": true}));
    assert!(mock.with_state(|state| state.requests.is_empty()));
    assert_eq!(cloud.call_count("poll"), 0);
    assert!(matches!(
        events.lock().unwrap().last(),
        Some(Progress::FlashHit)
    ));

    let mock_timeout = MockOss::start();
    let mut cloud_timeout = TestCloud::new(&mock_timeout);
    cloud_timeout.default_poll = json!({"code": 0, "data": {}});
    let events = Arc::new(Mutex::new(Vec::new()));
    let record = events.clone();
    let result = upload_file(
        &cloud_timeout,
        &path,
        "",
        None,
        &CancelToken::new(),
        Some(Physical {
            provider: Arc::new(make_provider()),
            limiter: None,
        }),
        move |event| record.lock().unwrap().push(event),
    )
    .await;
    assert!(matches!(result, Err(UploadError::Timeout(_))));
    assert_eq!(cloud_timeout.call_count("poll"), 30);
    let recorded = events.lock().unwrap();
    assert!(
        !recorded
            .iter()
            .any(|event| matches!(event, Progress::FlashHit))
    );
    assert!(!mock_timeout.with_state(|state| state.objects.is_empty()));
}

fn failed_large_body(size: u64) {
    let mock = MockOss::start();
    mock.with_state(|s| s.fail_part = Some(2));
    let cloud = TestCloud::new(&mock);
    let physical = Physical {
        provider: Arc::new(make_provider()),
        limiter: None,
    };
    let file = tempfile::NamedTempFile::new().unwrap();
    file.as_file().set_len(size).unwrap();
    let error = physical
        .send(
            &cloud.token["data"],
            file.path(),
            size,
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap_err();
    assert!(matches!(error, UploadError::Storage("part")));
    mock.with_state(|s| {
        assert_eq!(s.aborted.len(), 1);
        assert!(s.objects.is_empty());
        let puts: Vec<_> = s.requests.iter().filter(|r| r.method == "PUT").collect();
        assert_eq!(puts.len(), 2);
        assert!(
            puts.iter()
                .all(|r| !r.query.is_empty() && r.body.len() == 1 << 20)
        );
    });
}

#[test]
fn failed_body_64_mib_stays_multipart() {
    failed_large_body(64 << 20);
}

#[test]
fn failed_body_128_mib_stays_multipart() {
    failed_large_body(128 << 20);
}

#[test]
fn resumable_multipart_returns_confirmed_size_and_aborts_on_failure() {
    let mock = MockOss::start();
    let provider = make_provider();
    let mut session = provider.session(target(&mock.url())).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("resumable.bin");
    let original = write_file(&path, 1024 * 1024 * 2 + 77);
    let mut progress = Vec::new();
    {
        let mut report = |uploaded: u64, total: u64| -> Result<(), UploadError> {
            progress.push((uploaded, total));
            Ok(())
        };
        assert_eq!(
            session.resumable(&path, 2, &mut report).unwrap(),
            original.len() as u64
        );
    }
    let last = progress.last().copied();
    assert_eq!(last, Some((original.len() as u64, original.len() as u64)));
    assert_eq!(
        mock.with_state(|state| state.objects.get(OBJECT).cloned())
            .unwrap(),
        original
    );

    let mock_fail = MockOss::start();
    mock_fail.with_state(|state| state.fail_part = Some(2));
    let provider = make_provider();
    let mut session = provider.session(target(&mock_fail.url())).unwrap();
    let mut report = |_: u64, _: u64| -> Result<(), UploadError> { Ok(()) };
    let error = session.resumable(&path, 2, &mut report).unwrap_err();
    assert!(matches!(error, UploadError::Storage("part")));
    assert!(mock_fail.with_state(|state| state.aborted.len() == 1 && state.objects.is_empty()));
}

fn wiring_config(extra: Value) -> serde_json::Map<String, Value> {
    let mut map = serde_json::Map::new();
    map.insert("oss_allowed_hosts".into(), json!(["127.0.0.1"]));
    if let Value::Object(items) = extra {
        for (key, value) in items {
            map.insert(key, value);
        }
    }
    map
}

#[test]
fn wiring_default_config_accepts_official_provider_endpoints() {
    let physical = crate::upload::wiring::physical_from_config(&serde_json::Map::new());
    for (provider, endpoint) in [
        (1, "https://bucket.oss-cn-hangzhou.aliyuncs.com"),
        (2, "https://bucket.cos.ap-shanghai.myqcloud.com"),
        (3, "https://bucket.obs.cn-north-4.myhuaweicloud.com"),
        (4, "https://bucket.tos-cn-beijing.volces.com"),
    ] {
        let case = Target {
            provider: Some(provider),
            ..target(endpoint)
        };
        let session = physical
            .provider
            .session(case)
            .unwrap_or_else(|err| panic!("provider={provider} endpoint={endpoint}: {err:?}"));
        drop(session);
    }
    let evil = physical
        .provider
        .session(target("https://evil.example"))
        .err()
        .unwrap();
    assert_eq!(
        evil.to_string(),
        UploadError::Config("endpoint host").to_string()
    );
}

#[tokio::test]
async fn wiring_invalid_allowlist_fails_before_oss_requests() {
    for config in [serde_json::Map::from_iter([(
        "oss_allowed_hosts".to_owned(),
        json!(["https://oss.example.invalid"]),
    )])] {
        let mock = MockOss::start();
        let cloud = TestCloud::new(&mock);
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), b"no-config").unwrap();
        let result = upload_file(
            &cloud,
            file.path(),
            "",
            None,
            &CancelToken::new(),
            Some(crate::upload::wiring::physical_from_config(&config)),
            |_| {},
        )
        .await;
        assert!(
            matches!(result, Err(UploadError::Config("allowed hosts"))),
            "result={result:?}"
        );
        assert!(mock.with_state(|state| state.requests.is_empty()));
        assert_eq!(cloud.call_count("poll"), 0);
    }
}

#[tokio::test]
async fn wiring_configured_provider_puts_bytes_with_independent_signature_and_progress() {
    let mock = MockOss::start();
    let cloud = TestCloud::new(&mock);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wired.bin");
    let original = write_file(&path, 4096);
    let events = Arc::new(Mutex::new(Vec::new()));
    let record = events.clone();
    let result = upload_file(
        &cloud,
        &path,
        "",
        None,
        &CancelToken::new(),
        Some(crate::upload::wiring::physical_from_config(&wiring_config(
            json!({}),
        ))),
        move |event| record.lock().unwrap().push(event),
    )
    .await
    .unwrap();
    assert_eq!(result["fileId"], "file-http");
    let requests = mock.with_state(|state| state.requests.clone());
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "PUT");
    assert_eq!(requests[0].path, format!("/{OBJECT}"));
    assert_eq!(requests[0].body, original);
    assert_signed_request(&requests[0]);
    assert!(
        requests[0]
            .headers
            .get("authorization")
            .unwrap()
            .starts_with(&format!("OSS {ACCESS}:"))
    );
    assert!(
        mock.with_state(|state| state.objects.get(OBJECT).cloned())
            .unwrap()
            == original
    );
    assert_eq!(cloud.call_count("poll"), 1);
    let recorded = events.lock().unwrap();
    assert!(matches!(recorded.last(), Some(Progress::Verifying)));
    assert!(
        recorded
            .iter()
            .any(|event| matches!(event, Progress::Uploading { uploaded, total, .. } if *total == 4096 && *uploaded <= 4096))
    );
}

#[tokio::test]
async fn wiring_rate_limit_uses_multipart_and_cancel_aborts_without_polling() {
    let mock = MockOss::start();
    let cloud = TestCloud::new(&mock);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wired-multipart.bin");
    let original = write_file(&path, 2 * 1024 * 1024 + 123);
    let result = upload_file(
        &cloud,
        &path,
        "",
        None,
        &CancelToken::new(),
        Some(crate::upload::wiring::physical_from_config(&wiring_config(
            json!({"upload_limit_kbps": 1048576}),
        ))),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(result["fileId"], "file-http");
    let requests = mock.with_state(|state| state.requests.clone());
    for request in &requests {
        assert_signed_request(request);
    }
    let parts: Vec<&MockRequest> = requests
        .iter()
        .filter(|request| {
            request.method == "PUT"
                && request.query.contains_key("uploadId")
                && request.query.contains_key("partNumber")
        })
        .collect();
    assert_eq!(parts.len(), 3);
    assert_eq!(
        parts.iter().map(|part| part.body.len()).collect::<Vec<_>>(),
        vec![1024 * 1024, 1024 * 1024, 123]
    );
    let complete = requests
        .iter()
        .find(|request| request.method == "POST" && request.query.contains_key("uploadId"))
        .unwrap();
    assert!(String::from_utf8_lossy(&complete.body).contains("<ETag>\"etag-1-1048576\"</ETag>"));
    assert_eq!(
        mock.with_state(|state| state.objects.get(OBJECT).cloned())
            .unwrap(),
        original
    );

    let mock_cancel = MockOss::start();
    let cloud_cancel = TestCloud::new(&mock_cancel);
    let cancel = CancelToken::new();
    let progress_cancel = cancel.clone();
    let result = upload_file(
        &cloud_cancel,
        &path,
        "",
        None,
        &cancel,
        Some(crate::upload::wiring::physical_from_config(&wiring_config(
            json!({"upload_limit_kbps": 1048576}),
        ))),
        move |event| {
            if matches!(event, Progress::Uploading { uploaded, .. } if uploaded > 0) {
                progress_cancel.cancel();
            }
        },
    )
    .await;
    assert!(
        matches!(result, Err(UploadError::Cancelled)),
        "result={result:?}"
    );
    let requests = mock_cancel.with_state(|state| state.requests.clone());
    assert!(requests.iter().any(|request| request.method == "DELETE"));
    assert!(
        !requests
            .iter()
            .any(|request| request.method == "POST" && request.query.contains_key("uploadId"))
    );
    assert_eq!(cloud_cancel.call_count("poll"), 0);
    assert!(mock_cancel.with_state(|state| state.objects.is_empty()));
}

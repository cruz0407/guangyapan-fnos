//! Remaining cloud business operations used by the Web host and CLI.
//! All requests go through the same isolated `CloudClient` transport; raw
//! envelopes are cleaned before they are returned or turned into errors.
use super::*;
use serde_json::Map;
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

/// D69: accept absent/null/false/string-zero business codes and unwrap a
/// nested `data.data` wrapper the same way the official Skill does.
fn checked_loose(mut envelope: Value) -> Result<Value> {
    if !envelope.is_object() {
        return Err(CloudError::InvalidResponse);
    }
    if !code_zero(&envelope["code"]) {
        let message = envelope["msg"]
            .as_str()
            .or_else(|| envelope["message"].as_str())
            .unwrap_or("未知错误");
        let safe: String = message
            .chars()
            .filter(|ch| !ch.is_control())
            .take(256)
            .collect();
        return Err(CloudError::Api(safe));
    }
    match envelope["data"].take() {
        Value::Null => Ok(json!({})),
        data @ Value::Object(_) => Ok(unwrap_nested_data(&data)),
        _ => Err(CloudError::InvalidResponse),
    }
}

/// Skill responses sometimes wrap the payload as `{data:{data:{...}}}`;
/// unwrap pure wrappers while keeping real payload containers intact.
fn unwrap_nested_data(value: &Value) -> Value {
    if let Value::Object(map) = value
        && let Some(inner) = map.get("data")
        && inner.is_object()
        && map.keys().all(|key| {
            matches!(
                key.as_str(),
                "data" | "code" | "msg" | "message" | "success"
            )
        })
    {
        return unwrap_nested_data(inner);
    }
    value.clone()
}

fn text_value(item: &Value, keys: &[&str]) -> String {
    for key in keys {
        if let Some(value) = item.get(*key) {
            match value {
                Value::String(text) if !text.trim().is_empty() => return text.trim().to_owned(),
                Value::Number(number) => return number.to_string(),
                _ => (),
            }
        }
    }
    String::new()
}

fn map_search_item(item: &Value) -> Option<Value> {
    let id = text_value(item, &["id", "fileId", "file_id", "resId"]);
    if id.is_empty() {
        return None;
    }
    let name = text_value(item, &["name", "fileName", "file_name"]);
    let explicit = item
        .get("type")
        .and_then(Value::as_str)
        .map(|value| value.trim().to_ascii_lowercase());
    let directory = match explicit.as_deref() {
        Some("directory" | "dir" | "folder") => true,
        Some("file") => false,
        _ => {
            text_value(item, &["resType", "res_type"]) == "2"
                || truthy(&item["isDir"])
                || truthy(&item["isFolder"])
        }
    };
    let size = item
        .get("size")
        .or_else(|| item.get("fileSize"))
        .or_else(|| item.get("file_size"))
        .and_then(|value| match value {
            Value::Number(number) => number.as_u64(),
            Value::String(text) => text.trim().parse::<u64>().ok(),
            _ => None,
        })
        .unwrap_or(0);
    let parent_id = text_value(item, &["parent_id", "parentId"]);
    Some(json!({
        "id": id,
        "name": name,
        "type": if directory { "directory" } else { "file" },
        "size": size,
        "parent_id": parent_id
    }))
}

/// Map the Skill `search` payload (`items`, `page`, `page_size`, `total`,
/// `has_more`). Missing totals stay `null` instead of being invented.
pub(super) fn map_search_data(
    data: &Value,
    requested_page: u32,
    requested_page_size: u32,
) -> Value {
    let items: Vec<Value> = ["items", "list", "records"]
        .iter()
        .find_map(|key| data.get(*key).and_then(Value::as_array))
        .map(|array| array.iter().filter_map(map_search_item).collect())
        .unwrap_or_default();
    let page = data
        .get("page")
        .and_then(Value::as_u64)
        .map(|value| value.min(u64::from(u32::MAX)) as u32)
        .unwrap_or(requested_page);
    let page_size = data
        .get("pageSize")
        .or_else(|| data.get("page_size"))
        .and_then(Value::as_u64)
        .map(|value| value.clamp(1, 100) as u32)
        .unwrap_or(requested_page_size);
    let total = data
        .get("total")
        .or_else(|| data.get("totalCount"))
        .and_then(Value::as_u64);
    let has_more = match data.get("hasMore").or_else(|| data.get("has_more")) {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|value| value != 0.0),
        Some(Value::String(text)) => matches!(text.trim(), "true" | "1"),
        _ => match total {
            Some(total) => (u64::from(page) + 1) * u64::from(page_size) < total,
            None => items.len() as u32 >= page_size,
        },
    };
    json!({
        "items": items,
        "page": page,
        "page_size": page_size,
        "total": total,
        "has_more": has_more
    })
}

fn decimal_text(value: &Value) -> Option<String> {
    match value {
        Value::Number(number) => Some(number.to_string()),
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                None
            } else if trimmed.parse::<f64>().is_ok() {
                Some(trimmed.to_owned())
            } else {
                None
            }
        }
        _ => None,
    }
}

fn find_decimal(data: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|key| data.get(*key).and_then(decimal_text))
}

/// Big-integer decimal subtraction (non-negative integers only) so byte
/// quotas are never rounded through `f64`.
fn subtract_decimal(total: &str, used: &str) -> Option<String> {
    let (a, b) = (total.trim(), used.trim());
    if a.is_empty()
        || b.is_empty()
        || !a.bytes().all(|byte| byte.is_ascii_digit())
        || !b.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let (a, b) = (a.trim_start_matches('0'), b.trim_start_matches('0'));
    if a.len() < b.len() || (a.len() == b.len() && a < b) {
        return Some("0".to_owned());
    }
    let mut digits = Vec::with_capacity(a.len());
    let (mut borrow, mut ai, mut bi) = (0i32, a.len(), b.len());
    let a_bytes = a.as_bytes();
    let b_bytes = b.as_bytes();
    while ai > 0 {
        let da = i32::from(a_bytes[ai - 1]) - 48;
        let db = if bi > 0 {
            bi -= 1;
            i32::from(b_bytes[bi]) - 48
        } else {
            0
        };
        let mut value = da - db - borrow;
        if value < 0 {
            value += 10;
            borrow = 1;
        } else {
            borrow = 0;
        }
        digits.push(char::from(b'0' + value as u8));
        ai -= 1;
    }
    while digits.len() > 1 && digits.last() == Some(&'0') {
        digits.pop();
    }
    Some(digits.into_iter().rev().collect())
}

fn reported_value(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Object(map) => {
            !matches!(map.get("reported"), Some(Value::Bool(false) | Value::Null))
        }
        _ => true,
    }
}

/// Preserve reported values while converting numeric byte amounts into
/// decimal strings; `reported:false`/`null` children become `null`, never 0.
fn normalize_rights_value(value: &Value, stringify_numbers: bool) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::new();
            for (key, child) in map {
                if key == "reported" {
                    out.insert(key.clone(), child.clone());
                    continue;
                }
                if !reported_value(child) {
                    out.insert(key.clone(), Value::Null);
                    continue;
                }
                out.insert(
                    key.clone(),
                    normalize_rights_value(child, stringify_numbers),
                );
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| {
                    if reported_value(item) {
                        normalize_rights_value(item, stringify_numbers)
                    } else {
                        Value::Null
                    }
                })
                .collect(),
        ),
        Value::Number(number) if stringify_numbers => Value::String(number.to_string()),
        other => other.clone(),
    }
}

fn lookup_category(root: &Value, aliases: &[&str]) -> Option<Value> {
    let object = root.as_object()?;
    for alias in aliases {
        if let Some(value) = object.get(*alias)
            && reported_value(value)
        {
            return Some(value.clone());
        }
    }
    for container in ["rights", "data", "result", "resources", "assets"] {
        if let Some(inner) = object.get(container).and_then(Value::as_object) {
            for alias in aliases {
                if let Some(value) = inner.get(*alias)
                    && reported_value(value)
                {
                    return Some(value.clone());
                }
            }
        }
    }
    None
}

fn space_from_assets(data: &Value) -> Option<Value> {
    let total = find_decimal(
        data,
        &[
            "totalSpaceSize",
            "totalSpace",
            "total_space",
            "spaceTotal",
            "totalStorage",
            "capacity",
            "total",
        ],
    );
    let used = find_decimal(
        data,
        &[
            "usedSpaceSize",
            "usedSpace",
            "used_space",
            "spaceUsed",
            "usedStorage",
            "used",
        ],
    );
    let remaining = find_decimal(
        data,
        &[
            "remainSpaceSize",
            "remainSpace",
            "remainingSpace",
            "freeSpace",
            "availableSpace",
        ],
    )
    .or_else(|| subtract_decimal(total.as_deref()?, used.as_deref()?));
    if total.is_none() && used.is_none() && remaining.is_none() {
        return None;
    }
    let mut out = Map::new();
    out.insert("reported".into(), json!(true));
    if let Some(total) = total {
        out.insert("total".into(), json!(total));
    }
    if let Some(used) = used {
        out.insert("used".into(), json!(used));
    }
    if let Some(remaining) = remaining {
        out.insert("remaining".into(), json!(remaining));
    }
    Some(Value::Object(out))
}

fn membership_from_assets(data: &Value) -> Option<Value> {
    for key in ["membership", "vipInfo", "vip_info", "vip", "member"] {
        if let Some(value) = data.get(key)
            && reported_value(value)
        {
            return Some(normalize_rights_value(value, false));
        }
    }
    let status = data
        .get("vipStatus")
        .or_else(|| data.get("vipLevel"))
        .or_else(|| data.get("vipType"));
    let expire = data
        .get("vipExpireTime")
        .or_else(|| data.get("vipExpire"))
        .or_else(|| data.get("vip_expire_time"));
    if status.is_none() && expire.is_none() {
        return None;
    }
    let mut out = Map::new();
    out.insert("reported".into(), json!(true));
    if let Some(status) = status {
        out.insert("status".into(), status.clone());
        out.insert("vipStatus".into(), status.clone());
        out.insert("active".into(), json!(status.as_f64() == Some(2.0)));
    }
    if let Some(expire) = expire {
        out.insert("expire_time".into(), expire.clone());
        out.insert("vipExpireTime".into(), expire.clone());
    }
    Some(Value::Object(out))
}

fn traffic_from_assets(data: &Value, aliases: &[&str]) -> Option<Value> {
    for source in [data, &data["trafficData"], &data["traffic_data"]] {
        for alias in aliases {
            if let Some(value) = source.get(*alias)
                && reported_value(value)
            {
                return Some(normalize_rights_value(value, true));
            }
        }
    }
    None
}

fn merge_category(rights: Option<Value>, assets: Option<Value>) -> Option<Value> {
    match (rights, assets) {
        (Some(Value::Object(mut primary)), Some(Value::Object(fallback))) => {
            for (key, value) in fallback {
                primary.entry(key).or_insert(value);
            }
            Some(Value::Object(primary))
        }
        (Some(primary), _) => Some(primary),
        (None, fallback) => fallback,
    }
}

const SPACE_ALIASES: &[&str] = &[
    "space",
    "spaceInfo",
    "space_info",
    "storage",
    "storageSpace",
    "storage_space",
    "quota",
    "capacity",
];
const UPLOAD_TRAFFIC_ALIASES: &[&str] = &[
    "upload_traffic",
    "uploadTraffic",
    "uploadTrafficInfo",
    "upload_traffic_info",
    "uploadTrafficData",
    "upload",
];
const HIGH_SPEED_TRAFFIC_ALIASES: &[&str] = &[
    "high_speed_download_traffic",
    "highSpeedDownloadTraffic",
    "highSpeedDownloadTrafficInfo",
    "high_speed_download_traffic_info",
    "highSpeedTraffic",
    "highSpeedDownload",
];
const MEMBERSHIP_ALIASES: &[&str] = &[
    "membership",
    "member",
    "vip",
    "vipInfo",
    "vip_info",
    "userRights",
    "user_rights",
];
const CAPABILITIES_ALIASES: &[&str] = &[
    "capabilities",
    "capability",
    "abilities",
    "features",
    "featureFlags",
    "rights",
    "permissions",
];

fn error_status(error: &CloudError) -> &'static str {
    match error {
        CloudError::Unauthorized => "unauthorized",
        _ => "unavailable",
    }
}

fn status_error(status: &str) -> &'static str {
    match status {
        "unauthorized" => "登录状态已失效，请重新登录",
        _ => "账号权益接口暂不可用",
    }
}

impl CloudClient {
    /// D69: Skill `account_rights` queries `get_assets` with rights and traffic
    /// flags enabled. The raw envelope stays available for legacy `/api/user`
    /// `assets` compatibility.
    pub async fn get_user_assets(&self) -> Result<Value> {
        self.post(
            "/assets/v1/get_assets",
            json!({"needRights": true, "needTrafficData": true}),
        )
        .await
    }

    /// D69: Skill `get_user_rights` (`POST {}`) returning the cleaned payload.
    pub async fn get_user_rights(&self) -> Result<Value> {
        let envelope = self
            .post("/nd.bizassets.s/v1/get_user_rights", json!({}))
            .await?;
        checked_loose(envelope)
    }

    /// D69: merge `get_assets` and `get_user_rights` into the Skill account
    /// rights shape. Unknown values stay `null` (never 0); byte quotas remain
    /// decimal strings; failures surface a clear status without inventing
    /// entitlements.
    pub async fn get_account_rights(&self) -> Value {
        let (assets_reply, rights_reply) =
            tokio::join!(self.get_user_assets(), self.get_user_rights());
        let assets_result = assets_reply.and_then(checked_loose);
        let (assets_data, assets_status, assets_error) = match assets_result {
            Ok(data) => (data, "ok", None),
            Err(error) => (json!({}), "failed", Some(error)),
        };
        let (rights_data, rights_status, rights_error) = match rights_reply {
            Ok(data) => (data, "ok", None),
            Err(error) => (json!({}), "failed", Some(error)),
        };
        let rights_ok = rights_status == "ok";
        let assets_ok = assets_status == "ok";

        let rights_space = if rights_ok {
            lookup_category(&rights_data, SPACE_ALIASES)
                .map(|value| normalize_rights_value(&value, true))
        } else {
            None
        };
        let rights_upload = if rights_ok {
            lookup_category(&rights_data, UPLOAD_TRAFFIC_ALIASES)
                .map(|value| normalize_rights_value(&value, true))
        } else {
            None
        };
        let rights_high_speed = if rights_ok {
            lookup_category(&rights_data, HIGH_SPEED_TRAFFIC_ALIASES)
                .map(|value| normalize_rights_value(&value, true))
        } else {
            None
        };
        let rights_membership = if rights_ok {
            lookup_category(&rights_data, MEMBERSHIP_ALIASES)
                .map(|value| normalize_rights_value(&value, false))
        } else {
            None
        };
        let rights_capabilities = if rights_ok {
            lookup_category(&rights_data, CAPABILITIES_ALIASES)
                .map(|value| normalize_rights_value(&value, false))
        } else {
            None
        };

        let assets_space = if assets_ok {
            space_from_assets(&assets_data)
        } else {
            None
        };
        let assets_upload = if assets_ok {
            traffic_from_assets(&assets_data, UPLOAD_TRAFFIC_ALIASES)
        } else {
            None
        };
        let assets_high_speed = if assets_ok {
            traffic_from_assets(&assets_data, HIGH_SPEED_TRAFFIC_ALIASES)
        } else {
            None
        };
        let assets_membership = if assets_ok {
            membership_from_assets(&assets_data)
        } else {
            None
        };
        let assets_capabilities = if assets_ok {
            lookup_category(&assets_data, CAPABILITIES_ALIASES)
                .map(|value| normalize_rights_value(&value, false))
        } else {
            None
        };

        let space = merge_category(rights_space, assets_space);
        let upload_traffic = merge_category(rights_upload, assets_upload);
        let high_speed_download_traffic = merge_category(rights_high_speed, assets_high_speed);
        let membership = merge_category(rights_membership, assets_membership);
        let capabilities = merge_category(rights_capabilities, assets_capabilities);
        let reported = space.is_some()
            || upload_traffic.is_some()
            || high_speed_download_traffic.is_some()
            || membership.is_some()
            || capabilities.is_some();
        let status = match (assets_ok, rights_ok) {
            (true, true) => "ok",
            (true, false) | (false, true) => "partial",
            (false, false) => {
                let statuses = [
                    assets_error.as_ref().map(error_status),
                    rights_error.as_ref().map(error_status),
                ];
                if statuses
                    .iter()
                    .flatten()
                    .any(|value| *value == "unauthorized")
                {
                    "unauthorized"
                } else {
                    "unavailable"
                }
            }
        };
        let mut out = Map::new();
        out.insert("status".into(), json!(status));
        out.insert("reported".into(), json!(reported));
        out.insert("space".into(), space.unwrap_or(Value::Null));
        out.insert(
            "upload_traffic".into(),
            upload_traffic.unwrap_or(Value::Null),
        );
        out.insert(
            "high_speed_download_traffic".into(),
            high_speed_download_traffic.unwrap_or(Value::Null),
        );
        out.insert("membership".into(), membership.unwrap_or(Value::Null));
        out.insert("capabilities".into(), capabilities.unwrap_or(Value::Null));
        out.insert("assets_status".into(), json!(assets_status));
        out.insert("user_rights_status".into(), json!(rights_status));
        if assets_ok {
            out.insert("assets".into(), assets_data);
        }
        if status != "ok" {
            out.insert("error".into(), json!(status_error(status)));
        }
        Value::Object(out)
    }

    /// D69: server-side full-disk search aligned with the Skill `search`
    /// operation (`POST /userres/v1/file/search_files`). `parent_id` is only
    /// sent when it is a non-empty string; omitting it searches all folders.
    pub async fn search_files(
        &self,
        keyword: &str,
        parent_id: Option<&str>,
        page: u32,
        page_size: u32,
        file_types: Option<&[u32]>,
    ) -> Result<Value> {
        let keyword = keyword.trim();
        if keyword.is_empty() {
            return Err(CloudError::Api("搜索关键词不能为空".into()));
        }
        let mut body = Map::new();
        body.insert("name".into(), json!(keyword));
        if let Some(parent) = parent_id.map(str::trim).filter(|value| !value.is_empty()) {
            body.insert("parentId".into(), json!(parent));
        }
        let page_size = page_size.clamp(1, 100);
        body.insert("page".into(), json!(page));
        body.insert("pageSize".into(), json!(page_size));
        if let Some(types) = file_types
            && !types.is_empty()
        {
            let mut dedup: Vec<u32> = Vec::new();
            for kind in types {
                if !(1..=11).contains(kind) {
                    return Err(CloudError::Api("无效的文件类型".into()));
                }
                if !dedup.contains(kind) {
                    dedup.push(*kind);
                }
            }
            if dedup.len() > 20 {
                return Err(CloudError::Api("文件类型数量超出上限".into()));
            }
            body.insert("fileTypes".into(), json!(dedup));
        }
        let envelope = self
            .post("/userres/v1/file/search_files", Value::Object(body))
            .await?;
        let data = checked_loose(envelope)?;
        Ok(map_search_data(&data, page, page_size))
    }

    pub async fn list_all_files(&self, parent: &str) -> Result<Vec<Value>> {
        self.collect_files(parent, std::convert::identity).await
    }

    pub async fn web_files(&self, parent: &str) -> Result<Vec<Value>> {
        self.collect_files(parent, normalize_web_file_page).await
    }

    async fn collect_files(
        &self,
        parent: &str,
        normalize: fn(Value) -> Value,
    ) -> Result<Vec<Value>> {
        let mut all = Vec::new();
        let mut seen = HashSet::new();
        for page in 0..500u32 {
            let data = normalize(self.list_files(parent, page, 100, 3, 1).await?);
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
        let data = checked(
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
        )?;
        Ok(normalize_trash_data(data))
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

    /// Walk every `list_task` page for the account. The first request keeps
    /// the legacy `{page,pageSize,type}` body; cursor-paginated responses are
    /// followed through `hasMore`/`cursor` and tasks are de-duplicated by id
    /// so repeated pages never double-count or double-delete.
    async fn collect_cloud_tasks(&self) -> Result<Vec<Value>> {
        let mut tasks: Vec<Value> = Vec::new();
        let mut seen_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut cursor: Option<String> = None;
        for page in 0..100u32 {
            let data = self
                .list_cloud_tasks_after(page, 100, 0, cursor.as_deref())
                .await?;
            let chunk = super::tasks::list_of(&data);
            let chunk_len = chunk.len();
            for task in chunk {
                // Keep one entry per task id so repeated cursor pages cannot
                // delete the same record twice or inflate the reported total.
                if let Some(id) = super::tasks::task_id(&task)
                    && !seen_ids.insert(id)
                {
                    continue;
                }
                tasks.push(task);
            }
            match super::tasks::continuation(&data, chunk_len, page, 100, cursor.as_deref()) {
                super::tasks::Continue::Next(next) => cursor = next,
                super::tasks::Continue::Stop => break,
            }
        }
        Ok(tasks)
    }

    pub async fn clear_cloud_task_records(&self) -> Result<Value> {
        let tasks = self.collect_cloud_tasks().await?;
        // Only terminal records are cleared: the official status codes mark
        // completed (2), failed (3) and partially completed (5) tasks. A
        // running task that already carries a placeholder `fileId` must keep
        // its record so the Web UI/STRM linkage can keep tracking it.
        let finished: Vec<Value> = tasks
            .iter()
            .filter(|task| super::tasks::finished(task))
            .cloned()
            .collect();
        let ids: Vec<String> = finished.iter().filter_map(super::tasks::task_id).collect();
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

// The browser listing deduplicates by string fileId before serializing.
// Normalize only that read path, not transfer traversal or folder creation.
fn normalize_web_file_page(mut data: Value) -> Value {
    if !data["list"].is_array() && !data["items"].is_array() && data["data"].is_object() {
        data = data["data"].take();
    }
    if !data["list"].is_array() && data["items"].is_array() {
        data["list"] = data["items"].take();
    }
    let mut page = normalize_trash_data(data);
    if let Some(items) = page["list"].as_array_mut() {
        for item in items {
            let Some(fields) = item.as_object_mut() else {
                continue;
            };
            for (canonical, aliases) in [
                ("fileId", ["file_id", "id"]),
                ("fileName", ["file_name", "name"]),
                ("fileSize", ["file_size", "size"]),
                ("resType", ["res_type", "type"]),
            ] {
                if !fields.contains_key(canonical)
                    && let Some(value) = aliases.iter().find_map(|key| fields.get(*key))
                {
                    fields.insert(canonical.into(), value.clone());
                }
            }
            if matches!(
                fields.get("resType").and_then(Value::as_str),
                Some("2" | "directory" | "dir" | "folder")
            ) {
                fields.insert("resType".into(), json!(2));
            }
        }
    }
    page
}

/// Normalize the trash `get_file_list` `data` payload so the Web client always
/// receives a canonical `list` array and lossless string ids. Missing, null or
/// non-array lists (for example when the cloud answered `data: null`) become
/// `[]`; nested `data.list` and `data` array shapes are lifted; numeric id
/// fields are stringified before JSON serialization. Every other upstream
/// field (`total`, ...) is preserved untouched.
fn normalize_trash_data(data: Value) -> Value {
    let Value::Object(mut object) = data else {
        return json!({"list": []});
    };
    let items = take_trash_items(&mut object)
        .into_iter()
        .map(|mut item| {
            stringify_trash_ids(&mut item);
            item
        })
        .collect();
    object.insert("list".to_owned(), Value::Array(items));
    Value::Object(object)
}

fn take_trash_items(object: &mut Map<String, Value>) -> Vec<Value> {
    if let Some(Value::Array(items)) = object.remove("list") {
        return items;
    }
    let nested = match object.get("data") {
        Some(Value::Array(items)) => Some((items.clone(), None)),
        Some(Value::Object(nested)) => nested
            .get("list")
            .and_then(Value::as_array)
            .map(|items| (items.clone(), nested.get("total").cloned())),
        _ => None,
    };
    if let Some((items, total)) = nested {
        if let Some(total) = total
            && !object.contains_key("total")
        {
            object.insert("total".to_owned(), total);
        }
        return items;
    }
    Vec::new()
}

fn stringify_trash_ids(item: &mut Value) {
    let Value::Object(object) = item else {
        return;
    };
    for key in ["fileId", "file_id", "id", "parentId", "parent_id"] {
        if let Some(Value::Number(number)) = object.get(key) {
            let text = number.to_string();
            object.insert(key.to_owned(), Value::String(text));
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_file_page_preserves_nested_numeric_identifiers() {
        let page = normalize_web_file_page(
            json!({"data":{"items":[null, {"file_id":1985040382926712915_i64,"parent_id":42,"file_name":"demo"}],"total":2}}),
        );
        assert_eq!(page["list"][1]["fileId"], "1985040382926712915");
        assert_eq!(page["list"][1]["parent_id"], "42");
        assert_eq!(page["list"][1]["fileName"], "demo");
        assert_eq!(page["total"], 2);
    }

    #[test]
    fn web_search_falls_back_to_valid_list_with_snake_case_fields() {
        let page = map_search_data(
            &json!({"items":null,"list":[{}, {"file_id":1985040382926712915_i64,"file_name":"demo","res_type":"2","file_size":"17"}]}),
            0,
            50,
        );
        assert_eq!(page["items"][0]["id"], "1985040382926712915");
        assert_eq!(page["items"][0]["name"], "demo");
        assert_eq!(page["items"][0]["type"], "directory");
        assert_eq!(page["items"][0]["size"], 17);
    }

    #[test]
    fn normalize_trash_data_makes_missing_or_null_lists_empty() {
        assert_eq!(normalize_trash_data(json!({})), json!({"list": []}));
        assert_eq!(
            normalize_trash_data(json!({"list": null, "total": 0})),
            json!({"list": [], "total": 0})
        );
        assert_eq!(
            normalize_trash_data(json!({"list": "bad"})),
            json!({"list": []})
        );
        assert_eq!(
            normalize_trash_data(json!({"data": null})),
            json!({"data": null, "list": []})
        );
        assert_eq!(normalize_trash_data(json!([])), json!({"list": []}));
    }

    #[test]
    fn normalize_trash_data_preserves_passthrough_lists() {
        let original = json!({"list": [{"fileId": "t1", "fileName": "trash.mp4"}], "total": 1});
        assert_eq!(normalize_trash_data(original.clone()), original);
    }

    #[test]
    fn normalize_trash_data_lifts_nested_lists_and_stringifies_ids() {
        let nested = normalize_trash_data(json!({
            "data": {
                "list": [{"id": 1985040382926712915_i64, "name": "a.mp4"}],
                "total": 1
            }
        }));
        assert_eq!(nested["list"][0]["id"], json!("1985040382926712915"));
        assert_eq!(nested["list"][0]["name"], json!("a.mp4"));
        assert_eq!(nested["total"], json!(1));

        let data_array = normalize_trash_data(json!({"data": [{"fileId": 10}]}));
        assert_eq!(data_array["list"], json!([{"fileId": "10"}]));

        let top = normalize_trash_data(json!({
            "list": [{"fileId": 1985040382926712915_i64, "parentId": 42, "total": 7}],
            "total": "2"
        }));
        assert_eq!(top["list"][0]["fileId"], json!("1985040382926712915"));
        assert_eq!(top["list"][0]["parentId"], json!("42"));
        assert_eq!(top["list"][0]["total"], json!(7));
        assert_eq!(top["total"], json!("2"));
    }
}

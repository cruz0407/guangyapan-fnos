//! Cloud collection (云添加) task list contract helpers shared by the Web
//! route, record clearing, CLI `tasks` and paired-integration polling.
//!
//! Live read-only evidence from the 1.3.34 NAS instance
//! (`GET /api/cloud-add/tasks`):
//! `{"statusCounts":[{},{"status":1},{"status":2},{"status":3},{"status":1},
//! {"status":5}]}` — the cloud omits `data.list` entirely when the account has
//! no task records (Go `omitempty` style), so a caller that requires
//! `Array.isArray(list)` silently keeps stale/optimistic cards forever.
//!
//! The official Skill 1.0.3 (`src/cloud-collection.mjs` `normalizeCloudTask`)
//! reads items from `data.list` with `taskId/status/progress/fileName/
//! totalSize/fileId/isDir/errCode/errMsg/files` and status codes
//! `0 PENDING / 1 RUNNING / 2 COMPLETED / 3 FAILED / 5 PARTIAL_COMPLETED`.
//! Status is authoritative for completion: the cloud creates the target file
//! (and can report its `fileId`) while the task is still running — observed on
//! the SNOS-334 folder where the 26 GB placeholder appeared 3 s after submit —
//! so a truthy `fileId` alone must never count as completion.

use serde_json::{Map, Value, json};

pub const STATUS_PENDING: i64 = 0;
pub const STATUS_RUNNING: i64 = 1;
pub const STATUS_COMPLETED: i64 = 2;
pub const STATUS_FAILED: i64 = 3;
/// Web UI optimistic pause marker; the cloud itself has no paused status.
pub const STATUS_PAUSED: i64 = 4;
pub const STATUS_PARTIAL: i64 = 5;

/// Exact integer from a JSON number or a decimal string (`"26242646022"`,
/// `"1985040382926712915"`). Non-integral or non-numeric values yield `None`.
pub fn integer(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64().or_else(|| {
            number
                .as_f64()
                .filter(|float| float.is_finite() && float.fract() == 0.0)
                .map(|float| float as i64)
        }),
        Value::String(text) => {
            let text = text.trim();
            if text.is_empty() {
                return None;
            }
            text.parse::<i64>().ok().or_else(|| {
                text.parse::<f64>()
                    .ok()
                    .filter(|float| float.is_finite() && float.fract() == 0.0)
                    .map(|float| float as i64)
            })
        }
        Value::Bool(flag) => Some(i64::from(*flag)),
        _ => None,
    }
}

/// Byte size from a JSON number or decimal string, clamped to non-negative.
pub fn size(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number) => number.as_u64().or_else(|| {
            number
                .as_f64()
                .filter(|float| float.is_finite() && *float >= 0.0)
                .map(|float| float as u64)
        }),
        Value::String(text) => {
            let text = text.trim();
            if text.is_empty() {
                return None;
            }
            text.parse::<u64>().ok().or_else(|| {
                text.parse::<f64>()
                    .ok()
                    .filter(|float| float.is_finite() && *float >= 0.0)
                    .map(|float| float as u64)
            })
        }
        _ => None,
    }
}

/// Percentage (`42`, `"42"`, `"42.5%"`); clamped to `0..=100`.
pub fn progress(value: &Value) -> Option<f64> {
    let parsed = match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().trim_end_matches('%').trim().parse::<f64>().ok(),
        _ => None,
    }?;
    parsed.is_finite().then(|| parsed.clamp(0.0, 100.0))
}

fn non_empty(value: &Value) -> bool {
    match value {
        Value::String(text) => !text.trim().is_empty(),
        Value::Number(number) => number.as_f64().is_some_and(|float| float != 0.0),
        Value::Bool(flag) => *flag,
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
        Value::Null => false,
    }
}

/// Official task status code, accepting numeric strings.
pub fn status(task: &Value) -> Option<i64> {
    integer(&task["status"])
}

fn field<'a>(task: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter()
        .find_map(|key| task.get(*key).filter(|value| !value.is_null()))
}

/// Numeric `errCode`; `"0"`/`null`/absent all mean "no error" (`0`).
pub fn error_code(task: &Value) -> i64 {
    field(task, &["errCode", "err_code", "errorCode"])
        .and_then(integer)
        .unwrap_or(0)
}

fn legacy_file_id(task: &Value) -> bool {
    field(task, &["fileId", "file_id"]).is_some_and(non_empty)
}

/// Loos
/// Cloud task completed successfully (status 2). When the server omits
/// `status` entirely (legacy fixtures) a non-empty `fileId` still counts as
/// completed. A running task that already carries a placeholder `fileId`
/// (`status` 0/1/4) is never treated as completed.
pub fn completed(task: &Value) -> bool {
    match status(task) {
        Some(STATUS_COMPLETED) => true,
        Some(_) => false,
        None => legacy_file_id(task),
    }
}

/// Terminal failure (status 3, or a non-zero `errCode` for a non-completed
/// task). A leftover error string `"0"` is not a failure.
pub fn failed(task: &Value) -> bool {
    match status(task) {
        Some(STATUS_COMPLETED) | Some(STATUS_PARTIAL) => false,
        Some(STATUS_FAILED) => true,
        Some(_) => error_code(task) != 0,
        None => error_code(task) != 0,
    }
}

/// Terminal record that may be cleared: completed, failed or partially
/// completed. Falls back to the legacy `fileId`/`errCode` markers only when
/// the server provides no usable `status`.
pub fn finished(task: &Value) -> bool {
    match status(task) {
        Some(STATUS_COMPLETED | STATUS_FAILED | STATUS_PARTIAL) => true,
        Some(_) => false,
        None => legacy_file_id(task) || error_code(task) != 0,
    }
}

/// Terminal success, including partial completion (status 2 or 5, or the
/// legacy `fileId` fallback when `status` is absent).
pub fn succeeded(task: &Value) -> bool {
    match status(task) {
        Some(STATUS_COMPLETED | STATUS_PARTIAL) => true,
        Some(_) => false,
        None => legacy_file_id(task),
    }
}

/// Stable task id string (numeric ids stay exact digits, never floats).
pub fn task_id(task: &Value) -> Option<String> {
    for key in ["taskId", "task_id", "id"] {
        let raw = &task[key];
        let text = match raw {
            Value::String(text) => text.trim().to_owned(),
            Value::Number(number) => number.to_string(),
            _ => continue,
        };
        if !text.is_empty() {
            return Some(text);
        }
    }
    None
}

/// Task items from a `list_task` data object: `list` (official Skill), plus
/// the legacy `tasks`/`items` aliases. Non-array or missing containers yield
/// an empty list — `statusCounts` is never reinterpreted as tasks.
pub fn list_of(data: &Value) -> Vec<Value> {
    for key in ["list", "tasks", "items"] {
        if let Some(items) = data.get(key).and_then(Value::as_array) {
            return items.clone();
        }
    }
    Vec::new()
}

fn normalize_number_fields(object: &mut Map<String, Value>) {
    for key in [
        "status",
        "progress",
        "totalSize",
        "fileSize",
        "size",
        "errCode",
        "createTime",
        "ctime",
    ] {
        let replacement = match object.get(key) {
            Some(Value::String(text)) => match key {
                "progress" => progress(&Value::String(text.clone())).map(|value| json!(value)),
                "status" | "errCode" | "createTime" | "ctime" => {
                    integer(&Value::String(text.clone())).map(|value| json!(value))
                }
                _ => size(&Value::String(text.clone())).map(|value| json!(value)),
            },
            _ => None,
        };
        if let Some(replacement) = replacement {
            object.insert(key.to_owned(), replacement);
        }
    }
    for key in ["taskId", "task_id", "fileId", "file_id"] {
        if let Some(Value::Number(number)) = object.get(key) {
            let text = number.to_string();
            object.insert(key.to_owned(), Value::String(text));
        }
    }
}

/// Convert numeric-string sizes/status/progress to JSON numbers and 64-bit ids
/// to lossless decimal strings, keeping every other field untouched.
pub fn normalize_task_item(item: &mut Value) {
    let Value::Object(object) = item else {
        return;
    };
    normalize_number_fields(object);
    if let Some(Value::Array(files)) = object.get_mut("files") {
        for file in files.iter_mut() {
            if let Value::Object(file_object) = file {
                normalize_number_fields(file_object);
            }
        }
    }
}

/// Normalize a `list_task` `data` payload: exactly one canonical `list`
/// array is always present (empty when the cloud omitted it), task items are
/// normalized, and every upstream field (`statusCounts`, `total`, `hasMore`,
/// `cursor`, ...) is preserved untouched.
pub fn normalize_list(data: Value) -> Value {
    let Value::Object(mut object) = data else {
        return json!({"list": []});
    };
    let keys = ["list", "tasks", "items"];
    if !keys
        .iter()
        .any(|key| object.get(*key).is_some_and(Value::is_array))
    {
        match object.remove("data") {
            Some(Value::Object(nested)) => {
                for (key, value) in nested {
                    if keys.contains(&key.as_str()) || !object.contains_key(&key) {
                        object.insert(key, value);
                    }
                }
            }
            Some(Value::Array(rows)) => {
                object.insert("list".into(), Value::Array(rows));
            }
            Some(other) => {
                object.insert("data".into(), other);
            }
            None => {}
        }
    }
    let mut items = Vec::new();
    for key in keys {
        if let Some(Value::Array(raw)) = object.remove(key) {
            for mut item in raw {
                normalize_task_item(&mut item);
                if let Value::Number(id) = &item["id"] {
                    item["id"] = Value::String(id.to_string());
                }
                items.push(item);
            }
            if key != "list" {
                object.remove("list");
            }
            break;
        }
    }
    object.insert("list".to_owned(), Value::Array(items));
    Value::Object(object)
}

/// Convert numeric 64-bit ids into decimal strings anywhere in a response so
/// ids like `1985040382926712915` never lose digits as JavaScript numbers.
pub fn stringify_ids(value: &mut Value) {
    match value {
        Value::Object(object) => {
            for key in ["taskId", "task_id", "fileId", "file_id"] {
                if let Some(Value::Number(number)) = object.get(key) {
                    let text = number.to_string();
                    object.insert(key.to_owned(), Value::String(text));
                }
            }
            for child in object.values_mut() {
                stringify_ids(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                stringify_ids(item);
            }
        }
        _ => (),
    }
}

/// Pagination decision for one `list_task` response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Continue {
    /// Request another page. `Some(cursor)` echoes a cursor-paginated
    /// continuation; `None` keeps the legacy incrementing `page` body.
    Next(Option<String>),
    /// No further page is needed.
    Stop,
}

/// Decide whether another `list_task` page is required.
///
/// Cursor-paginated responses (`hasMore`/`cursor` present, as the official
/// Skill validates) are driven only by those fields; legacy page-based
/// responses keep the `page`/`total`/`pageSize` rules. An empty or repeated
/// cursor stops pagination instead of looping on the same page forever.
pub fn continuation(
    data: &Value,
    list_len: usize,
    page: u32,
    page_size: u32,
    current_cursor: Option<&str>,
) -> Continue {
    if list_len == 0 {
        return Continue::Stop;
    }
    let has_more = data.get("hasMore").and_then(Value::as_bool);
    let cursor = data
        .get("cursor")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if has_more.is_some() || cursor.is_some() {
        if has_more == Some(false) {
            return Continue::Stop;
        }
        let Some(next) = cursor else {
            return Continue::Stop;
        };
        if current_cursor == Some(next) {
            return Continue::Stop;
        }
        return Continue::Next(Some(next.to_owned()));
    }
    let total = integer(&data["total"]).unwrap_or(0);
    let size = page_size.max(1);
    if list_len < size as usize || (total > 0 && (i64::from(page) + 1) * i64::from(size) >= total) {
        return Continue::Stop;
    }
    Continue::Next(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_task_lists_keep_numeric_aliases_and_counts() {
        let data = normalize_list(
            json!({"data":{"tasks":[{"id":1985040382926712915_i64}],"statusCounts":[2]}}),
        );
        assert_eq!(data["list"][0]["id"], "1985040382926712915");
        assert_eq!(data["statusCounts"], json!([2]));
    }

    #[test]
    fn live_empty_payload_gets_a_canonical_empty_list_and_keeps_counts() {
        let live = json!({
            "statusCounts":[{},{"status":1},{"status":2},{"status":3},{"status":1},{"status":5}]
        });
        let normalized = normalize_list(live.clone());
        assert_eq!(normalized["list"], json!([]));
        assert_eq!(normalized["statusCounts"], live["statusCounts"]);
        assert!(!normalized["statusCounts"].as_array().unwrap().is_empty());
        assert!(
            list_of(&live).is_empty(),
            "counts are never fabricated as tasks"
        );
        assert_eq!(normalize_list(Value::Null), json!({"list": []}));
    }

    #[test]
    fn task_list_accepts_official_and_alias_containers() {
        let official = json!({"list":[{"taskId":"t1","status":1}],"total":1});
        assert_eq!(list_of(&official).len(), 1);
        let alias = json!({"tasks":[{"taskId":"t2","status":2}],"hasMore":false});
        assert_eq!(normalize_list(alias)["list"][0]["taskId"], json!("t2"));
        let items = json!({"items":[{"taskId":"t3"}],"cursor":"c2"});
        assert_eq!(normalize_list(items)["list"][0]["taskId"], json!("t3"));
        // A null/omitted list with counts must not turn into fake tasks.
        let nulls = json!({"list":null,"total":0});
        assert_eq!(normalize_list(nulls)["list"], json!([]));
    }

    #[test]
    fn huge_values_and_numeric_strings_survive_normalization() {
        let mut item = json!({
            "taskId": 1985040382926712915_i64,
            "status": "1",
            "progress": "0%",
            "totalSize": "26242646022",
            "fileId": 1985040393043357778_i64,
            "errCode": "0",
            "files": [{"name":"SNOS-334.mp4","size":"26242646022","progress":"12.5%","status":"1","btIndex":0,"selected":true}]
        });
        normalize_task_item(&mut item);
        assert_eq!(item["taskId"], json!("1985040382926712915"));
        assert_eq!(item["fileId"], json!("1985040393043357778"));
        assert_eq!(item["status"], json!(1));
        assert_eq!(item["progress"], json!(0.0));
        assert_eq!(item["totalSize"], json!(26242646022_u64));
        assert_eq!(item["errCode"], json!(0));
        assert_eq!(item["files"][0]["size"], json!(26242646022_u64));
        assert_eq!(item["files"][0]["progress"], json!(12.5));
        assert_eq!(size(&json!("26242646022")), Some(26_242_646_022));
        assert_eq!(progress(&json!("120%")), Some(100.0));
        assert_eq!(progress(&json!("-3")), Some(0.0));
        assert_eq!(progress(&json!("n/a")), None);
        assert_eq!(integer(&json!("12.0")), Some(12));
    }

    #[test]
    fn status_is_authoritative_over_placeholder_file_id() {
        let running_with_file =
            json!({"taskId":"t1","status":1,"fileId":"placeholder","errCode":"0"});
        assert!(!completed(&running_with_file));
        assert!(
            !failed(&running_with_file),
            "errCode \"0\" is not a failure"
        );
        assert!(
            !finished(&running_with_file),
            "running tasks must not be cleared"
        );

        let done = json!({"taskId":"t2","status":2,"progress":"100","fileId":"f2"});
        assert!(completed(&done) && finished(&done) && !failed(&done));
        assert_eq!(status(&done), Some(2));

        let failed_task = json!({"taskId":"t3","status":3,"errMsg":"quota"});
        assert!(failed(&failed_task) && finished(&failed_task) && !completed(&failed_task));

        let partial = json!({"taskId":"t4","status":5,"fileId":"f4"});
        assert!(
            finished(&partial) && succeeded(&partial) && !completed(&partial) && !failed(&partial)
        );

        let string_status = json!({"taskId":"t5","status":"2","fileId":"f5"});
        assert!(completed(&string_status));

        // Legacy payloads without any status keep the fileId/errCode fallback.
        let legacy_done = json!({"taskId":"t6","fileId":"f6"});
        assert!(completed(&legacy_done) && finished(&legacy_done));
        let legacy_failed = json!({"taskId":"t7","errCode":9});
        assert!(failed(&legacy_failed) && finished(&legacy_failed) && !completed(&legacy_failed));
        // Explicit status wins even when a legacy marker is present.
        let paused = json!({"taskId":"t8","status":4,"fileId":"f8"});
        assert!(!completed(&paused) && !failed(&paused) && !finished(&paused));
    }

    #[test]
    fn stringify_ids_is_lossless_and_idempotent() {
        let mut reply = json!({"code":0,"data":{"taskId":1985040382926712915_i64,"fileId":10}});
        stringify_ids(&mut reply);
        assert_eq!(reply["data"]["taskId"], json!("1985040382926712915"));
        assert_eq!(reply["data"]["fileId"], json!("10"));
        let once = reply.clone();
        stringify_ids(&mut reply);
        assert_eq!(reply, once);
        // Non-id numeric fields (status/progress/size) stay numeric.
        let mut list = json!({"code":0,"data":{"list":[{"taskId":7,"status":1,"progress":12,"totalSize":99}]}});
        stringify_ids(&mut list);
        assert_eq!(list["data"]["list"][0]["taskId"], json!("7"));
        assert_eq!(list["data"]["list"][0]["status"], json!(1));
        assert_eq!(list["data"]["list"][0]["progress"], json!(12));
        assert_eq!(list["data"]["list"][0]["totalSize"], json!(99));
        assert_eq!(task_id(&json!({"taskId": 42})), Some("42".to_owned()));
        assert_eq!(task_id(&json!({"status": 2})), None);
        assert_eq!(task_id(&json!({"task_id": "  t9 "})), Some("t9".to_owned()));
    }

    #[test]
    fn continuation_handles_legacy_pages_and_cursor_pages() {
        // Legacy page API: a short page or reaching `total` stops paging.
        let short = json!({"list": [{"taskId": "t1"}], "total": 1});
        assert_eq!(continuation(&short, 1, 0, 100, None), Continue::Stop);
        let full = json!({"list": [], "total": 250});
        assert_eq!(
            continuation(&full, 100, 0, 100, None),
            Continue::Next(None),
            "a full page with more totals left requests the next page"
        );
        assert_eq!(
            continuation(&full, 100, 2, 100, None),
            Continue::Stop,
            "third page reaches total 250"
        );
        let omitted = json!({"statusCounts": [{}, {"status": 1}]});
        assert_eq!(continuation(&omitted, 0, 0, 100, None), Continue::Stop);

        // Cursor API: driven by hasMore/cursor only, even for short pages.
        let first = json!({"list": [{"taskId": "t1"}], "hasMore": true, "cursor": "c2"});
        assert_eq!(
            continuation(&first, 1, 0, 100, None),
            Continue::Next(Some("c2".to_owned()))
        );
        assert_eq!(
            continuation(&first, 1, 1, 100, Some("c2")),
            Continue::Stop,
            "a non-advancing cursor stops instead of looping"
        );
        let last = json!({"list": [{"taskId": "t2"}], "hasMore": false, "cursor": "c3"});
        assert_eq!(continuation(&last, 1, 1, 100, Some("c2")), Continue::Stop);
        let no_cursor = json!({"list": [{"taskId": "t1"}], "hasMore": true, "cursor": ""});
        assert_eq!(
            continuation(&no_cursor, 1, 0, 100, None),
            Continue::Stop,
            "hasMore without a usable cursor must not loop on page 0"
        );
        let empty = json!({"list": [], "hasMore": true, "cursor": "c2"});
        assert_eq!(continuation(&empty, 0, 0, 100, None), Continue::Stop);
    }
}

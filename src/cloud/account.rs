use super::*;
use contracts::{AccountPort, Login, RefreshCause, SessionVersion};
use std::time::{SystemTime, UNIX_EPOCH};
const PROFILE: &str = "/v1/user/me";
pub(super) type Persistence = dyn Fn(&Value) -> Result<()> + Send + Sync;

pub(super) struct Session {
    authorization: HeaderValue,
    pub(super) access: String,
    pub(super) refresh: String,
    expiry: f64,
    version: u64,
    // Rotation stays in one account epoch; login/logout change it. Never replay
    // a prior account's request under another identity after a late 401.
    epoch: u64,
}
fn upload_protocol_path(path: &str) -> bool {
    matches!(
        path,
        "/userres/v2/get_res_center_token"
            | "/userres/v1/get_res_center_resume_token"
            | "/userres/v1/check_can_flash_upload"
            | "/userres/v1/file/get_info_by_task_id"
            | "/userres/v1/file/delete_upload_task"
            | "/userres/v1/file/create_dir"
    )
}

/// Official agent headers only send `x-device-id` for a UUIDv5-like id.
fn is_agent_device_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
        && (bytes[14] == b'5' || bytes[14] == b'4')
}

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}
fn expires(exp: f64, clock: f64) -> bool {
    let seconds = if exp > 1e10 { exp / 1000. } else { exp };
    clock >= seconds - 300.
}
impl Session {
    pub(super) fn new(
        access: String,
        refresh: String,
        expiry: f64,
        version: u64,
        epoch: u64,
    ) -> Result<Self> {
        let mut authorization = HeaderValue::from_str(&format!("Bearer {access}"))
            .map_err(|_| CloudError::Unauthorized)?;
        authorization.set_sensitive(true);
        Ok(Self {
            access,
            refresh,
            expiry,
            authorization,
            version,
            epoch,
        })
    }
    fn expired(&self) -> bool {
        self.access.is_empty() || expires(self.expiry, now())
    }
}
impl CloudClient {
    /// Install before cloning. Callback merges the private patch atomically;
    /// never log it or re-enter this client from inside the callback.
    pub fn with_persistence(
        mut self,
        save: impl Fn(&Value) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.persist = Arc::new(save);
        self
    }
    fn commit(
        &self,
        slot: &mut Arc<Session>,
        next: Session,
        logout: bool,
        sub: Option<&str>,
    ) -> Result<()> {
        let mut patch = json!({"access_token":next.access,"refresh_token":next.refresh,"expires_at":next.expiry});
        if logout {
            patch["sub"] = json!("");
            patch["expires_at"] = json!(0);
        } else if let Some(sub) = sub {
            patch["sub"] = json!(sub);
        }
        (self.persist)(&patch)?;
        *slot = Arc::new(next);
        Ok(())
    }
    async fn rotated(&self, old: &Session) -> Result<Session> {
        if old.refresh.is_empty() {
            return Err(CloudError::Unauthorized);
        }
        let url = format!("{ACCOUNT}/v1/auth/token");
        validate_official_url(&url)?;
        let body = json!({"client_id":CLIENT_ID,"client_secret":CLIENT_SECRET,"grant_type":"refresh_token","refresh_token":old.refresh});
        let data = Self::receive(
            self.http
                .post(url)
                .timeout(Duration::from_secs(10))
                .header(CONTENT_TYPE, "application/json")
                .body(body.to_string()),
        )
        .await?;
        let access = data["access_token"]
            .as_str()
            .filter(|v| !v.trim().is_empty())
            .ok_or(CloudError::InvalidResponse)?;
        let refresh = data["refresh_token"]
            .as_str()
            .filter(|v| !v.is_empty())
            .unwrap_or(&old.refresh);
        let ttl = data["expires_in"].as_f64().unwrap_or(7200.);
        Session::new(
            access.into(),
            refresh.into(),
            now() + ttl,
            old.version + 1,
            old.epoch,
        )
    }
    async fn rotate(&self, slot: &mut Arc<Session>) -> Result<()> {
        match self.rotated(slot).await {
            Ok(next) => self.commit(slot, next, false, None),
            Err(err) => {
                println!("Failed to refresh token: cloud authentication failed");
                Err(err)
            }
        }
    }
    fn request(
        &self,
        s: &Session,
        path: &'static str,
        content_type: &str,
        body: Vec<u8>,
    ) -> Result<reqwest::RequestBuilder> {
        let url = if path == PROFILE {
            format!("{ACCOUNT}{PROFILE}")
        } else {
            format!("{API}{path}")
        };
        validate_official_url(&url)?;
        let mut req = if path == PROFILE {
            self.http.get(url)
        } else {
            // The v2 resource-center endpoints reject requests that omit the
            // web device fingerprint headers (`did`/`smid`) with a business
            // parameter error. Send them with the legacy identity headers on
            // every authenticated API call. Values stay private: never logged.
            let mut req = self
                .http
                .post(url)
                .body(body)
                .header("accept", "application/json, text/plain, */*")
                .header("did", self.device_id.as_str())
                .header("smid", self.smid.as_str())
                .header("traceparent", traceparent());
            if upload_protocol_path(path) {
                // Official upload SDK agent headers (dt/x-platform-version 13,
                // device name/model). Keep D33 did/smid/accept/traceparent too.
                req = req
                    .header("x-platform-version", "13")
                    .header("x-device-name", "fnOS-NAS")
                    .header("x-device-model", "fnOS-NAS");
                if is_agent_device_uuid(&self.device_id) {
                    req = req.header("x-device-id", self.device_id.as_str());
                }
            }
            req
        };
        req = req
            .header(AUTHORIZATION, s.authorization.clone())
            .header(CONTENT_TYPE, content_type)
            .header("av", "1.1.0")
            .header("vc", "1008")
            .header(
                "dt",
                if upload_protocol_path(path) {
                    "13"
                } else {
                    "5"
                },
            );
        Ok(req)
    }
    pub(super) async fn authorized(
        &self,
        path: &'static str,
        content_type: &str,
        body: Vec<u8>,
    ) -> Result<(Value, Arc<Session>)> {
        let mut slot = self.session.lock().await;
        if slot.expired() && !slot.refresh.is_empty() {
            // Like the legacy client, a failed proactive refresh still tries the current bearer.
            if let Err(CloudError::Persistence) = self.rotate(&mut slot).await {
                return Err(CloudError::Persistence);
            }
        }
        let used = slot.clone();
        drop(slot);
        let req = self.request(&used, path, content_type, body)?;
        let retry = req.try_clone().ok_or(CloudError::Transport)?;
        match Self::receive(req).await {
            Err(CloudError::Unauthorized) if !used.refresh.is_empty() => {
                let mut slot = self.session.lock().await;
                if slot.epoch != used.epoch {
                    return Err(CloudError::Unauthorized);
                }
                if slot.version == used.version && self.rotate(&mut slot).await.is_err() {
                    return Err(CloudError::Unauthorized);
                }
                let fresh = slot.clone();
                drop(slot);
                // Build with a replacement header rather than appending a second Bearer.
                let mut request = retry.build().map_err(|_| CloudError::Transport)?;
                request
                    .headers_mut()
                    .insert(AUTHORIZATION, fresh.authorization.clone());
                let retry = reqwest::RequestBuilder::from_parts(self.http.clone(), request);
                Ok((Self::receive(retry).await?, fresh))
            }
            other => Ok((other?, used)),
        }
    }
    async fn validate(&self, candidate: &Session) -> Result<Value> {
        let mut profile =
            Self::receive(self.request(candidate, PROFILE, "application/json", vec![])?).await?;
        if !["name", "nickname", "sub"]
            .iter()
            .any(|key| profile[*key].as_str().is_some_and(|s| !s.is_empty()))
        {
            return Err(CloudError::InvalidResponse);
        }
        profile["is_logged_in"] = json!(true);
        Ok(clean(
            profile,
            &[&candidate.access, &candidate.refresh],
            false,
        ))
    }
    pub(super) async fn accept_with(
        &self,
        access: &str,
        refresh: &str,
        ttl: f64,
        sub: Option<&str>,
    ) -> Result<(Value, SessionVersion)> {
        let mut slot = self.session.lock().await;
        let ttl = if ttl.is_finite() && ttl > 0. {
            ttl
        } else {
            7200.
        };
        let mut next = Session::new(
            access.trim().into(),
            refresh.trim().into(),
            now() + ttl,
            slot.version + 1,
            slot.epoch + 1,
        )?;
        let user = match self.validate(&next).await {
            Err(CloudError::Unauthorized) if !next.refresh.is_empty() => {
                next = self.rotated(&next).await?;
                self.validate(&next).await?
            }
            other => other?,
        };
        self.commit(&mut slot, next, false, sub)?;
        Ok((user, SessionVersion(slot.version)))
    }
    async fn accept(&self, access: &str, refresh: &str) -> Result<(Value, SessionVersion)> {
        self.accept_with(access, refresh, 7200., None).await
    }
    pub async fn login_with_tokens(&self, access: &str, refresh: &str) -> Result<Value> {
        match self.accept(access, refresh).await {
            Ok((user, _)) => Ok(json!({"status":"success","user":user})),
            Err(CloudError::Persistence) => Err(CloudError::Persistence),
            Err(_) => Ok(json!({"status":"failed","error":"Token 验证失败"})),
        }
    }
    pub async fn get_user_profile(&self) -> Value {
        if !self.session.lock().await.access.is_empty()
            && let Ok(mut user) = self.send(PROFILE, "application/json", vec![]).await
        {
            user["is_logged_in"] = json!(true);
            return user;
        }
        json!({"is_logged_in":false,"name":"未登录","nickname":"未登录"})
    }
    pub async fn logout(&self) -> Result<()> {
        let mut slot = self.session.lock().await;
        let next = Session::new(
            String::new(),
            String::new(),
            0.,
            slot.version + 1,
            slot.epoch + 1,
        )?;
        self.commit(&mut slot, next, true, None)
    }
    pub async fn session_version(&self) -> SessionVersion {
        SessionVersion(self.session.lock().await.version)
    }
}
impl AccountPort for CloudClient {
    async fn login(&self, candidate: Login<'_>) -> Result<SessionVersion> {
        self.accept(candidate.access_token, candidate.refresh_token)
            .await
            .map(|(_, v)| v)
    }
    async fn refresh(
        &self,
        observed: SessionVersion,
        cause: RefreshCause,
    ) -> Result<SessionVersion> {
        let mut slot = self.session.lock().await;
        if slot.version == observed.0 && (cause == RefreshCause::Unauthorized || slot.expired()) {
            self.rotate(&mut slot).await?;
        }
        Ok(SessionVersion(slot.version))
    }
    async fn logout(&self) -> Result<()> {
        CloudClient::logout(self).await
    }
}
#[test]
fn boundary() {
    for unit in [1., 1000.] {
        let t = 1_700_000_000.;
        assert!(expires((t + 300.) * unit, t));
        assert!(!expires((t + 301.) * unit, t));
    }
}

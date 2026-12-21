//! AccountPort is implemented by CloudClient. StsPort must be supplied by
//! the transfer layer; no production OSS transport is provided here.
use super::CloudError;
use std::future::Future;

/// Private input; deliberately no Debug, Display, Clone or Serialize.
pub struct Login<'a> {
    pub access_token: &'a str,
    pub refresh_token: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionVersion(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefreshCause {
    Expiring,
    Unauthorized,
}

/// Implementers must validate the candidate profile before commit, keep the
/// previous session on failure and never return account secrets to the caller.
/// Concurrent invalidations for the same version must share a single refresh.
/// An old generation must never overwrite a new login or a logout.
pub trait AccountPort: Send + Sync {
    fn login(
        &self,
        candidate: Login<'_>,
    ) -> impl Future<Output = Result<SessionVersion, CloudError>> + Send;
    fn refresh(
        &self,
        observed: SessionVersion,
        cause: RefreshCause,
    ) -> impl Future<Output = Result<SessionVersion, CloudError>> + Send;
    fn logout(&self) -> impl Future<Output = Result<(), CloudError>> + Send;
}

/// OSS adapter input only; never expose these fields to Web or CLI.
pub struct StsGrant<'a> {
    pub access_key_id: &'a str,
    pub secret_access_key: &'a str,
    pub session_token: &'a str,
    pub endpoint: &'a str,
    pub bucket: &'a str,
    pub object_path: &'a str,
}

pub trait StsPort: Send + Sync {
    fn upload(
        &self,
        grant: StsGrant<'_>,
        path: &std::path::Path,
    ) -> impl Future<Output = Result<(), CloudError>> + Send;
}

#[cfg(test)]
mod tests {
    use super::*;
    // Compile-only contract tests: these intentionally do not simulate account
    // success, verify a password, refresh tokens or construct an OSS request.
    fn send<T: Send>(_: T) {}
    fn login_signature(port: &impl AccountPort, input: Login<'_>) {
        send(port.login(input));
        send(port.logout());
    }
    fn refresh_signature(port: &impl AccountPort, version: SessionVersion) {
        send(port.refresh(version, RefreshCause::Expiring));
    }
    fn invalidation_signature(port: &impl AccountPort, version: SessionVersion) {
        send((
            port.refresh(version, RefreshCause::Unauthorized),
            port.refresh(version, RefreshCause::Unauthorized),
        ));
    }
    fn sts_signature(port: &impl StsPort, grant: StsGrant<'_>, path: &std::path::Path) {
        send(port.upload(grant, path));
    }
    struct Unwired;
    impl AccountPort for Unwired {
        async fn login(&self, _: Login<'_>) -> Result<SessionVersion, CloudError> {
            Err(CloudError::Unauthorized)
        }
        async fn refresh(
            &self,
            _: SessionVersion,
            _: RefreshCause,
        ) -> Result<SessionVersion, CloudError> {
            Err(CloudError::Unauthorized)
        }
        async fn logout(&self) -> Result<(), CloudError> {
            Err(CloudError::Unauthorized)
        }
    }
    impl StsPort for Unwired {
        async fn upload(&self, _: StsGrant<'_>, _: &std::path::Path) -> Result<(), CloudError> {
            Err(CloudError::Unauthorized)
        }
    }
    #[test]
    fn token_login_port_is_send_only() {
        login_signature(
            &Unwired,
            Login {
                access_token: "fixture",
                refresh_token: "fixture",
            },
        );
    }
    #[test]
    fn expiry_port_takes_observed_version() {
        refresh_signature(&Unwired, SessionVersion(1));
    }
    #[test]
    fn concurrent_401_port_allows_shared_borrow() {
        invalidation_signature(&Unwired, SessionVersion(1));
    }
    #[test]
    fn sts_port_borrows_ephemeral_grant() {
        sts_signature(
            &Unwired,
            StsGrant {
                access_key_id: "fixture",
                secret_access_key: "fixture",
                session_token: "fixture",
                endpoint: "https://invalid.invalid",
                bucket: "fixture",
                object_path: "fixture",
            },
            std::path::Path::new("fixture"),
        );
    }
}

//! Design boundary only. No credentials, SDK, network or checkpoint writes here.
use crate::hash::CancelToken;
use std::{future::Future, path::Path};

/// Resolve a provider-1 token into a scoped SDK session. Implementors must
/// require HTTPS with verified host, forbid redirects to untrusted hosts,
/// and keep STS secrets out of diagnostics, progress and resume records.
pub trait StsProvider {
    type Session: OssSession;
    type Error;
    fn session(
        &self,
        token_data: &serde_json::Value,
    ) -> impl Future<Output = Result<Self::Session, Self::Error>> + Send;
}

/// Session is scoped to a single bucket and object. A checkpoint is valid only
/// for that object and the original source fingerprint and part size.
pub struct Checkpoint {
    pub bucket: String,
    pub object: String,
    pub upload_id: String,
    pub md5: String,
    pub size: u64,
    pub part_size: u64,
    pub committed: Vec<Part>,
}
pub struct Part {
    pub number: u32,
    pub etag: String,
    pub size: u64,
}

pub trait OssSession {
    type Error;
    fn put(
        &self,
        path: &Path,
        cancel: &CancelToken,
        progress: &(dyn Fn(u64, u64) + Sync),
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;
    fn initiate(&self) -> impl Future<Output = Result<String, Self::Error>> + Send;
    /// Aggregate all pages before reconciling with a local checkpoint.
    fn list_parts(&self, id: &str) -> impl Future<Output = Result<Vec<Part>, Self::Error>> + Send;
    fn upload_part(
        &self,
        id: &str,
        number: u32,
        bytes: &[u8],
        cancel: &CancelToken,
    ) -> impl Future<Output = Result<Part, Self::Error>> + Send;
    fn complete(
        &self,
        id: &str,
        ordered: &[Part],
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;
    /// Must remain callable after the transfer cancellation flag is set.
    fn abort(&self, id: &str) -> impl Future<Output = Result<(), Self::Error>> + Send;
}

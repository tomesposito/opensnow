//! Limit the REST client's resolving FileIO to reads with delegated keys.
//! Paths arrive from the provider in metadata, manifests and data files.
use bytes::Bytes;
use futures::stream::BoxStream;
use iceberg::{
    io::{
        FileMetadata, FileRead, FileWrite, InputFile, OutputFile, Storage, StorageConfig,
        StorageFactory, CLIENT_REGION, S3_ACCESS_KEY_ID, S3_DISABLE_CONFIG_LOAD,
        S3_DISABLE_EC2_METADATA, S3_ENDPOINT, S3_PATH_STYLE_ACCESS, S3_REGION,
        S3_SECRET_ACCESS_KEY, S3_SESSION_TOKEN,
    },
    Error, ErrorKind, Result,
};
use iceberg_storage_opendal::OpenDalResolvingStorageFactory;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub(super) fn loopback(url: &Url) -> bool {
    matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
}

pub(super) fn valid_endpoint(url: &Url, local: bool) -> bool {
    url.username().is_empty()
        && url.password().is_none()
        && (url.scheme() == "https" || (local && loopback(url) && url.scheme() == "http"))
}

fn denied() -> Error {
    Error::new(ErrorKind::FeatureUnsupported, "shared file access refused")
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct SharedFiles {
    pub local_files: bool,
}

#[typetag::serde]
impl StorageFactory for SharedFiles {
    fn build(&self, config: &StorageConfig) -> Result<Arc<dyn Storage>> {
        // Only pass flat storage settings. In particular a server cannot ask
        // OpenDAL to assume a role, read host credentials or skip signing.
        let vended = [S3_ACCESS_KEY_ID, S3_SECRET_ACCESS_KEY, S3_SESSION_TOKEN]
            .iter()
            .all(|k| config.get(k).is_some_and(|v| !v.trim().is_empty()));
        if !vended && !self.local_files {
            return Err(denied());
        }
        if let Some(endpoint) = config.get(S3_ENDPOINT) {
            let url = Url::parse(endpoint).map_err(|_| denied())?;
            if !valid_endpoint(&url, self.local_files) {
                return Err(denied());
            }
        }
        let keys = [
            S3_ACCESS_KEY_ID,
            S3_SECRET_ACCESS_KEY,
            S3_SESSION_TOKEN,
            S3_ENDPOINT,
            S3_REGION,
            CLIENT_REGION,
            S3_PATH_STYLE_ACCESS,
        ];
        let safe = StorageConfig::new()
            .with_props(
                keys.into_iter()
                    .filter_map(|k| config.get(k).map(|v| (k, v))),
            )
            .with_prop(S3_DISABLE_CONFIG_LOAD, "true")
            .with_prop(S3_DISABLE_EC2_METADATA, "true");
        Ok(Arc::new(SharedStorage {
            inner: OpenDalResolvingStorageFactory::new().build(&safe)?,
            local_files: self.local_files,
            vended,
        }))
    }
}

#[derive(Serialize, Deserialize)]
struct SharedStorage {
    inner: Arc<dyn Storage>,
    local_files: bool,
    vended: bool,
}

impl std::fmt::Debug for SharedStorage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SharedStorage")
    }
}

#[typetag::serde]
#[async_trait::async_trait]
impl Storage for SharedStorage {
    fn new_input(&self, path: &str) -> Result<InputFile> {
        if self.local_files && path.starts_with('/') {
            return self.inner.new_input(&format!("file://{path}"));
        }
        let local = self.local_files && path.starts_with("file:/");
        let object = self.vended
            && ["s3://", "s3a://", "s3n://"]
                .iter()
                .any(|s| path.starts_with(s));
        if !local && !object {
            return Err(denied());
        }
        self.inner.new_input(path)
    }
    async fn exists(&self, path: &str) -> Result<bool> {
        self.new_input(path)?.exists().await
    }
    async fn metadata(&self, path: &str) -> Result<FileMetadata> {
        self.new_input(path)?.metadata().await
    }
    async fn read(&self, path: &str) -> Result<Bytes> {
        self.new_input(path)?.read().await
    }
    async fn reader(&self, path: &str) -> Result<Box<dyn FileRead>> {
        self.new_input(path)?.reader().await
    }
    fn new_output(&self, _: &str) -> Result<OutputFile> {
        Err(denied())
    }
    async fn write(&self, _: &str, _: Bytes) -> Result<()> {
        Err(denied())
    }
    async fn writer(&self, _: &str) -> Result<Box<dyn FileWrite>> {
        Err(denied())
    }
    async fn delete(&self, _: &str) -> Result<()> {
        Err(denied())
    }
    async fn delete_prefix(&self, _: &str) -> Result<()> {
        Err(denied())
    }
    async fn delete_stream(&self, _: BoxStream<'static, String>) -> Result<()> {
        Err(denied())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_access_is_read_only_and_never_uses_host_credentials() {
        let external = SharedFiles { local_files: false };
        let local = SharedFiles { local_files: true };
        let empty = StorageConfig::new();
        assert!(external.build(&empty).is_err());
        let files = local.build(&empty).unwrap();
        assert!(files.new_input("s3://fixture/events").is_err());
        assert!(files.new_input("/tmp/events").is_ok());
        assert!(files.new_output("file:///tmp/events").is_err());

        let keys = empty
            .with_prop(S3_ACCESS_KEY_ID, "temporary")
            .with_prop(S3_SECRET_ACCESS_KEY, "key")
            .with_prop(S3_SESSION_TOKEN, "session");
        let objects = external.build(&keys).unwrap();
        assert!(objects.new_input("file:///tmp/events").is_err());
        assert!(objects.new_input("/tmp/events").is_err());
        assert!(objects.new_input("s3://fixture/events").is_ok());
        assert!(objects.new_output("s3://fixture/events").is_err());
        assert!(external
            .build(&keys.with_prop(S3_ENDPOINT, "http://127.0.0.1"))
            .is_err());
    }
}

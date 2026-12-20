//! Network transport for the updater. All endpoints must be HTTPS. Input is
//! size-limited so a hostile endpoint cannot exhaust memory.

use crate::model::{MANIFEST_SCHEMA_VERSION, UpdateManifest};
use std::collections::BTreeMap;
use thiserror::Error;

/// Manifest responses larger than this are rejected.
pub const MAX_MANIFEST_BYTES: usize = 2 * 1024 * 1024;
/// Installer downloads larger than this are rejected unless the manifest's
/// declared size is larger (still capped by `HARD_MAX_DOWNLOAD_BYTES`).
pub const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;
/// Absolute cap regardless of manifest-declared size.
pub const HARD_MAX_DOWNLOAD_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("only https URLs are allowed")]
    InsecureUrl,
    #[error("manifest too large")]
    ManifestTooLarge,
    #[error("invalid manifest: {0}")]
    InvalidManifest(String),
    #[error("manifest schema version {0} is newer than supported {1}")]
    UnsupportedSchema(u32, u32),
    #[error("download too large")]
    DownloadTooLarge,
    #[error("http status {0}")]
    HttpStatus(u16),
    #[error("network error: {0}")]
    Network(String),
}

impl pg_error::StructuredError for TransportError {
    fn code(&self) -> pg_error::ErrorCode {
        pg_error::ErrorCode::UpdateFailed
    }

    fn fields(&self) -> BTreeMap<String, String> {
        let mut fields = BTreeMap::new();
        match self {
            Self::InsecureUrl => {
                fields.insert("kind".into(), "insecure_url".into());
            }
            Self::ManifestTooLarge => {
                fields.insert("kind".into(), "manifest_too_large".into());
            }
            Self::InvalidManifest(message) => {
                fields.insert("kind".into(), "invalid_manifest".into());
                fields.insert("message".into(), message.clone());
            }
            Self::UnsupportedSchema(found, supported) => {
                fields.insert("kind".into(), "unsupported_schema".into());
                fields.insert("schema_version".into(), found.to_string());
                fields.insert("supported_version".into(), supported.to_string());
            }
            Self::DownloadTooLarge => {
                fields.insert("kind".into(), "download_too_large".into());
            }
            Self::HttpStatus(status) => {
                fields.insert("kind".into(), "http_status".into());
                fields.insert("status".into(), status.to_string());
            }
            Self::Network(message) => {
                fields.insert("kind".into(), "network".into());
                fields.insert("message".into(), message.clone());
            }
        }
        fields
    }
}

impl From<TransportError> for pg_error::AppError {
    fn from(error: TransportError) -> Self {
        pg_error::AppError::from_structured(error)
    }
}

/// Fetch and parse an update manifest.
pub fn check(manifest_url: &str) -> Result<UpdateManifest, TransportError> {
    if !manifest_url.starts_with("https://") {
        return Err(TransportError::InsecureUrl);
    }
    let response = ureq::get(manifest_url)
        .call()
        .map_err(|e| TransportError::Network(e.to_string()))?;
    if response.status() != 200 {
        return Err(TransportError::HttpStatus(response.status()));
    }
    use std::io::Read;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_MANIFEST_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| TransportError::Network(e.to_string()))?;
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err(TransportError::ManifestTooLarge);
    }
    let manifest = UpdateManifest::from_json(&bytes)
        .map_err(|e| TransportError::InvalidManifest(e.to_string()))?;
    if manifest.schema_version > MANIFEST_SCHEMA_VERSION {
        return Err(TransportError::UnsupportedSchema(
            manifest.schema_version,
            MANIFEST_SCHEMA_VERSION,
        ));
    }
    Ok(manifest)
}

/// Progress reported by [`download`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadProgress {
    pub received: u64,
    pub total: Option<u64>,
}

/// Download an asset to `dest`, invoking `on_progress` as bytes arrive.
/// Returns the number of bytes written.
pub fn download<F>(
    url: &str,
    declared_size: u64,
    dest: &std::path::Path,
    mut on_progress: F,
) -> Result<u64, TransportError>
where
    F: FnMut(DownloadProgress),
{
    if !url.starts_with("https://") {
        return Err(TransportError::InsecureUrl);
    }
    let cap = if declared_size == 0 {
        MAX_DOWNLOAD_BYTES
    } else {
        declared_size.min(HARD_MAX_DOWNLOAD_BYTES)
    };

    let response = ureq::get(url)
        .call()
        .map_err(|e| TransportError::Network(e.to_string()))?;
    if response.status() != 200 {
        return Err(TransportError::HttpStatus(response.status()));
    }
    let total = response
        .header("Content-Length")
        .and_then(|v| v.parse::<u64>().ok());

    use std::io::{Read, Write};
    let mut reader = response.into_reader();
    let mut file = std::fs::File::create(dest)
        .map_err(|e| TransportError::Network(format!("cannot create download: {e}")))?;
    let mut buffer = [0u8; 64 * 1024];
    let mut received = 0u64;
    loop {
        let n = reader
            .read(&mut buffer)
            .map_err(|e| TransportError::Network(e.to_string()))?;
        if n == 0 {
            break;
        }
        received += n as u64;
        if received > cap {
            return Err(TransportError::DownloadTooLarge);
        }
        file.write_all(&buffer[..n])
            .map_err(|e| TransportError::Network(format!("cannot write download: {e}")))?;
        on_progress(DownloadProgress {
            received,
            total: total.or(Some(declared_size)),
        });
    }
    Ok(received)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_https_manifest() {
        assert!(matches!(
            check("http://example.test/update.json"),
            Err(TransportError::InsecureUrl)
        ));
    }
}

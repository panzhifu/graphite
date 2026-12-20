//! Update cache: downloads land in a `.partial` file and are only committed
//! to their final name after hash and signature verification succeeds. A
//! crash mid-download therefore never leaves a runnable-looking bad file.

use crate::{
    model::ReleaseAsset,
    signature::{VerifyError, verify_hash, verify_signature},
    transport::{DownloadProgress, download},
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CacheError {
    #[error("download failed: {0}")]
    Download(String),
    #[error("verification failed: {0}")]
    Verify(#[from] VerifyError),
    #[error("filesystem error: {0}")]
    Io(String),
}

impl pg_error::StructuredError for CacheError {
    fn code(&self) -> pg_error::ErrorCode {
        pg_error::ErrorCode::UpdateFailed
    }

    fn fields(&self) -> BTreeMap<String, String> {
        match self {
            Self::Download(message) => {
                let mut fields = BTreeMap::new();
                fields.insert("kind".into(), "download".into());
                fields.insert("message".into(), message.clone());
                fields
            }
            Self::Verify(error) => {
                let mut fields = pg_error::StructuredError::fields(error);
                fields.insert("kind".into(), "verify".into());
                fields
            }
            Self::Io(message) => {
                let mut fields = BTreeMap::new();
                fields.insert("kind".into(), "io".into());
                fields.insert("message".into(), message.clone());
                fields
            }
        }
    }
}

impl From<CacheError> for pg_error::AppError {
    fn from(error: CacheError) -> Self {
        pg_error::AppError::from_structured(error)
    }
}

/// A verified download cached on disk, ready to install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedUpdate {
    pub version: String,
    pub path: PathBuf,
    pub sha256: String,
}

/// Download and verify an asset into `cache_dir`.
pub fn fetch_and_verify<F>(
    version: &str,
    asset: &ReleaseAsset,
    public_key_b64: &str,
    cache_dir: &Path,
    on_progress: F,
) -> pg_error::AppResult<CachedUpdate>
where
    F: FnMut(DownloadProgress),
{
    std::fs::create_dir_all(cache_dir).map_err(|e| CacheError::Io(e.to_string()))?;
    let file_name = if asset.name.is_empty() {
        sanitize_file_name(&asset.url)
    } else {
        sanitize_file_name(&asset.name)
    };
    let final_path = cache_dir.join(file_name);
    let partial = cache_dir.join(format!(
        "{}.partial",
        final_path.file_name().unwrap_or_default().to_string_lossy()
    ));

    let written = download(&asset.url, asset.size, &partial, on_progress)
        .map_err(|e| CacheError::Download(e.to_string()))?;
    let bytes = std::fs::read(&partial).map_err(|e| CacheError::Io(e.to_string()))?;
    if written != bytes.len() as u64 {
        return Err(CacheError::Io("downloaded file changed while reading".into()).into());
    }

    let result = (|| {
        verify_hash(&bytes, &asset.sha256)?;
        if !asset.signature.is_empty() {
            verify_signature(version, &asset.sha256, &asset.signature, public_key_b64)?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        let _ = std::fs::remove_file(&partial);
        return Err(CacheError::Verify(error).into());
    }

    if final_path.exists() {
        std::fs::remove_file(&final_path).map_err(|e| CacheError::Io(e.to_string()))?;
    }
    std::fs::rename(&partial, &final_path).map_err(|e| CacheError::Io(e.to_string()))?;
    Ok(CachedUpdate {
        version: version.to_string(),
        path: final_path,
        sha256: asset.sha256.clone(),
    })
}

/// Read a previously verified cached update, re-verifying before use.
pub fn verified_cached(
    version: &str,
    asset: &ReleaseAsset,
    public_key_b64: &str,
    cache_dir: &Path,
) -> Option<CachedUpdate> {
    let file_name = if asset.name.is_empty() {
        sanitize_file_name(&asset.url)
    } else {
        sanitize_file_name(&asset.name)
    };
    let path = cache_dir.join(file_name);
    let bytes = std::fs::read(&path).ok()?;
    verify_hash(&bytes, &asset.sha256).ok()?;
    if !asset.signature.is_empty()
        && verify_signature(version, &asset.sha256, &asset.signature, public_key_b64).is_err()
    {
        return None;
    }
    Some(CachedUpdate {
        version: version.to_string(),
        path,
        sha256: asset.sha256.clone(),
    })
}

fn sanitize_file_name(input: &str) -> String {
    let name = input.rsplit('/').next().unwrap_or("update.bin");
    let name = name.split('?').next().unwrap_or("update.bin");
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '.' | '-' | '_' => c,
            _ => '_',
        })
        .collect();
    if cleaned.is_empty() {
        "update.bin".to_string()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::signature_statement, signature::sha256_hex};
    use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
    use ed25519_dalek::{Signer, SigningKey};

    fn signed_asset(bytes: &[u8], version: &str) -> (ReleaseAsset, String) {
        let signing = SigningKey::from_bytes(&[3u8; 32]);
        let public = BASE64.encode(signing.verifying_key().to_bytes());
        let hash = sha256_hex(bytes);
        let sig = BASE64.encode(
            signing
                .sign(signature_statement(version, &hash).as_bytes())
                .to_bytes(),
        );
        (
            ReleaseAsset {
                url: "https://example.test/update.bin".into(),
                sha256: hash,
                size: bytes.len() as u64,
                name: "update.bin".into(),
                signature: sig,
            },
            public,
        )
    }

    #[test]
    fn sanitize_file_name_strips_path_and_query() {
        assert_eq!(sanitize_file_name("https://x.test/a/b?c=1"), "b");
        assert_eq!(sanitize_file_name(""), "update.bin");
    }

    #[test]
    fn verified_cached_reverify_rejects_tampered_file() {
        let dir = tempfile::tempdir().unwrap();
        let (asset, public) = signed_asset(b"installer bytes", "0.2.0");
        let path = dir.path().join("update.bin");
        std::fs::write(&path, b"installer bytes").unwrap();

        assert!(verified_cached("0.2.0", &asset, &public, dir.path()).is_some());
        assert!(verified_cached("9.9.9", &asset, &public, dir.path()).is_none());

        std::fs::write(&path, b"tampered").unwrap();
        assert!(verified_cached("0.2.0", &asset, &public, dir.path()).is_none());
    }
}

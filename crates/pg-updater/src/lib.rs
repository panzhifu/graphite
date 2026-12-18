//! Update checking, downloading and verification for Graphite.
//!
//! Pure logic crate: no GPUI types, no app state. Callers supply a manifest
//! URL and a base64 Ed25519 public key; this crate decides whether a newer
//! release exists, downloads it into a cache directory, verifies it, and
//! hands back a path the host can open. Installing/restarting is the host's
//! job (see `pg-app`).

mod cache;
mod model;
mod signature;
mod transport;

pub use cache::{CacheError, CachedUpdate, fetch_and_verify, verified_cached};
pub use model::{
    InstallPlan, MANIFEST_SCHEMA_VERSION, ReleaseAsset, UpdateManifest, is_newer,
    signature_statement, target_key,
};
pub use signature::{VerifyError, sha256_hex, verify_hash, verify_signature};
pub use transport::{
    DownloadProgress, HARD_MAX_DOWNLOAD_BYTES, MAX_DOWNLOAD_BYTES, MAX_MANIFEST_BYTES,
    TransportError,
};

/// Result of checking a manifest against the running version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheck {
    /// A newer version is available for this target.
    Available {
        version: String,
        notes: String,
        asset: ReleaseAsset,
        install: Box<InstallPlan>,
    },
    /// The published version is not newer than the running one.
    UpToDate,
}

/// Check a manifest URL and decide whether an update is available for `target`.
pub fn check_for_update(
    manifest_url: &str,
    current_version: &str,
    target: &str,
) -> Result<UpdateCheck, TransportError> {
    let manifest = transport::check(manifest_url)?;
    if !is_newer(&manifest.version, current_version) {
        return Ok(UpdateCheck::UpToDate);
    }
    let asset = manifest
        .asset_for(target)
        .ok_or_else(|| TransportError::InvalidManifest(format!("no asset for {target}")))?
        .clone();
    Ok(UpdateCheck::Available {
        version: manifest.version,
        notes: manifest.notes,
        asset,
        install: Box::new(manifest.install),
    })
}

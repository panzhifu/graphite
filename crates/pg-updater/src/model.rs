//! Update manifest data shape and version helpers.
//!
//! The manifest is a signed, versioned JSON document published alongside a
//! release. Every field defaults where possible so a newer manifest can add
//! fields without breaking older clients.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Current manifest format version. A manifest with a newer version is
/// rejected rather than partially interpreted.
pub const MANIFEST_SCHEMA_VERSION: u32 = 1;

/// One downloadable release asset for a target platform.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseAsset {
    /// HTTPS URL of the installer / archive.
    pub url: String,
    /// SHA-256 of the downloaded file, lowercase hex.
    pub sha256: String,
    /// Size in bytes, used for progress display and sanity checks.
    #[serde(default)]
    pub size: u64,
    /// File name to save the download as.
    #[serde(default)]
    pub name: String,
    /// Ed25519 signature over `version|sha256`, base64-encoded.
    #[serde(default)]
    pub signature: String,
}

/// How the host should install an available update.
///
/// `Open` preserves the legacy behavior: open the downloaded asset with the
/// OS shell. `SelfReplace` carries a signed helper that replaces the running
/// executable after the host exits.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InstallPlan {
    #[default]
    Open,
    SelfReplace {
        updater: ReleaseAsset,
    },
}

/// A published update manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateManifest {
    /// Manifest schema version; missing means 1.
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// Semantic version of the release, with or without a leading `v`.
    pub version: String,
    /// RFC3339 publication time.
    #[serde(default)]
    pub pub_date: String,
    /// Human-readable release notes (Markdown).
    #[serde(default)]
    pub notes: String,
    /// Assets keyed by `<os>-<arch>` (e.g. `windows-x86_64`).
    #[serde(default)]
    pub platforms: BTreeMap<String, ReleaseAsset>,
    /// Installation strategy. Missing means legacy shell-open behavior.
    #[serde(default)]
    pub install: InstallPlan,
}

fn default_schema_version() -> u32 {
    MANIFEST_SCHEMA_VERSION
}

impl UpdateManifest {
    /// Parse a manifest from JSON bytes.
    pub fn from_json(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(bytes)
    }

    /// Select the asset for the given target key, e.g. `windows-x86_64`.
    pub fn asset_for(&self, target: &str) -> Option<&ReleaseAsset> {
        self.platforms.get(target)
    }
}

/// Compare two version strings using semantic versioning. A leading `v` is
/// ignored. Invalid versions never compare as newer.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    let parse = |s: &str| semver::Version::parse(s.trim_start_matches('v')).ok();
    match (parse(candidate), parse(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// Build the target key used in `platforms`, from `std::env` constants.
pub fn target_key(os: &str, arch: &str) -> String {
    format!("{os}-{arch}")
}

/// The statement signed by the release signer. Binding the version to the
/// content hash prevents a proxy from substituting an older or altered file.
pub fn signature_statement(version: &str, sha256: &str) -> String {
    format!("graphite-update-v1\nversion:{version}\nsha256:{sha256}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_comparison_ignores_v_prefix() {
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
        assert!(!is_newer("garbage", "0.1.0"));
    }

    #[test]
    fn manifest_defaults_and_asset_lookup() {
        let json = r#"{"version":"0.2.0","platforms":{"windows-x86_64":{"url":"https://example.test/a.exe","sha256":"abc"}}}"#;
        let manifest = UpdateManifest::from_json(json.as_bytes()).unwrap();
        assert_eq!(manifest.schema_version, MANIFEST_SCHEMA_VERSION);
        assert_eq!(manifest.asset_for("windows-x86_64").unwrap().sha256, "abc");
        assert!(manifest.asset_for("linux-x86_64").is_none());
        assert_eq!(manifest.install, InstallPlan::Open);
    }

    #[test]
    fn manifest_self_replace_install_plan_parses() {
        let json = r#"{
            "version":"0.2.0",
            "platforms":{"windows-x86_64":{"url":"https://example.test/a.exe","sha256":"abc"}},
            "install":{"kind":"self_replace","updater":{"url":"https://example.test/u.exe","sha256":"def"}}
        }"#;
        let manifest = UpdateManifest::from_json(json.as_bytes()).unwrap();
        assert!(
            matches!(manifest.install, InstallPlan::SelfReplace { updater } if updater.sha256 == "def")
        );
    }

    #[test]
    fn signature_statement_binds_version_and_hash() {
        assert_eq!(
            signature_statement("0.2.0", "deadbeef"),
            "graphite-update-v1\nversion:0.2.0\nsha256:deadbeef"
        );
    }

    #[test]
    fn target_key_maps_platform_names() {
        assert_eq!(target_key("windows", "x86_64"), "windows-x86_64");
        assert_eq!(target_key("macos", "aarch64"), "macos-aarch64");
    }
}

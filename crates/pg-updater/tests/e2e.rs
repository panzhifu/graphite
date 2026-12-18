//! End-to-end proof: a release asset signed by the signing flow is accepted
//! by the verifier, while a tampered asset or a version mismatch is rejected.

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use ed25519_dalek::{Signer, SigningKey};
use pg_updater::{
    ReleaseAsset, UpdateManifest, fetch_and_verify, sha256_hex, signature_statement,
    verified_cached, verify_hash, verify_signature,
};

fn signed_asset(bytes: &[u8], version: &str, name: &str) -> (ReleaseAsset, String) {
    let signing = SigningKey::from_bytes(&[42u8; 32]);
    let public = BASE64.encode(signing.verifying_key().to_bytes());
    let hash = sha256_hex(bytes);
    let sig = BASE64.encode(
        signing
            .sign(signature_statement(version, &hash).as_bytes())
            .to_bytes(),
    );
    (
        ReleaseAsset {
            url: String::new(),
            sha256: hash,
            size: bytes.len() as u64,
            name: name.to_string(),
            signature: sig,
        },
        public,
    )
}

#[test]
fn signed_release_is_verified_and_cache_reuse_works() {
    let dir = tempfile::tempdir().unwrap();
    let installer = b"graphite installer payload";
    let (asset, public) = signed_asset(installer, "0.2.0", "graphite.exe");

    let manifest = UpdateManifest {
        schema_version: pg_updater::MANIFEST_SCHEMA_VERSION,
        version: "0.2.0".into(),
        notes: "release notes".into(),
        pub_date: String::new(),
        platforms: [("windows-x86_64".to_string(), asset.clone())].into(),
        install: Default::default(),
    };
    let json = serde_json::to_vec(&manifest).unwrap();
    let parsed = UpdateManifest::from_json(&json).unwrap();
    assert_eq!(parsed.version, "0.2.0");
    assert_eq!(parsed.asset_for("windows-x86_64").unwrap(), &asset);

    // Pre-place a verified cache file and prove it is reused without network.
    let cached_path = dir.path().join("graphite.exe");
    std::fs::write(&cached_path, installer).unwrap();
    let cached = verified_cached("0.2.0", &asset, &public, dir.path()).unwrap();
    assert_eq!(cached.path, cached_path);
    assert!(verified_cached("9.9.9", &asset, &public, dir.path()).is_none());

    // Tampering invalidates the hash check (signature still matches the
    // manifest's declared hash; the two checks cover different threats).
    std::fs::write(&cached_path, b"tampered").unwrap();
    assert!(verified_cached("0.2.0", &asset, &public, dir.path()).is_none());
    assert!(verify_hash(b"tampered", &asset.sha256).is_err());
    // A different version cannot reuse the same signature.
    assert!(verify_signature("9.9.9", &asset.sha256, &asset.signature, &public).is_err());
}

#[test]
fn non_https_download_is_rejected_without_writing_partial() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("asset.bin");
    std::fs::write(&path, b"data").unwrap();
    let asset = ReleaseAsset {
        url: format!("file://{}", path.display()),
        sha256: sha256_hex(b"data"),
        size: 4,
        name: "asset.bin".into(),
        signature: String::new(),
    };
    let result = fetch_and_verify("0.2.0", &asset, "", dir.path(), |_| {});
    assert!(result.is_err());
    assert!(!dir.path().join("asset.bin.partial").exists());
}

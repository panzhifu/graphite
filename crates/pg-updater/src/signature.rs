//! Download integrity verification: SHA-256 plus Ed25519 signature over a
//! version-bound statement. Both are checked before a download is cached or
//! installed, so a tampered manifest cannot substitute an older build.

use crate::model::signature_statement;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum VerifyError {
    #[error("sha256 mismatch: expected {expected}, got {actual}")]
    HashMismatch { expected: String, actual: String },
    #[error("invalid sha256 in manifest")]
    InvalidHash,
    #[error("invalid base64 public key")]
    InvalidPublicKey,
    #[error("invalid base64 signature")]
    InvalidSignature,
    #[error("signature does not match this release")]
    BadSignature,
}

impl pg_error::StructuredError for VerifyError {
    fn code(&self) -> pg_error::ErrorCode {
        pg_error::ErrorCode::UpdateFailed
    }

    fn fields(&self) -> BTreeMap<String, String> {
        let mut fields = BTreeMap::new();
        match self {
            Self::HashMismatch { expected, actual } => {
                fields.insert("kind".into(), "hash_mismatch".into());
                fields.insert("expected".into(), expected.clone());
                fields.insert("actual".into(), actual.clone());
            }
            Self::InvalidHash => {
                fields.insert("kind".into(), "invalid_hash".into());
            }
            Self::InvalidPublicKey => {
                fields.insert("kind".into(), "invalid_public_key".into());
            }
            Self::InvalidSignature => {
                fields.insert("kind".into(), "invalid_signature".into());
            }
            Self::BadSignature => {
                fields.insert("kind".into(), "bad_signature".into());
            }
        }
        fields
    }
}

impl From<VerifyError> for pg_error::AppError {
    fn from(error: VerifyError) -> Self {
        pg_error::AppError::from_structured(error)
    }
}

/// Lowercase hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    use std::fmt::Write as _;
    let mut out = String::with_capacity(64);
    for byte in digest {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Verify that `bytes` hashes to `expected_hex`.
pub fn verify_hash(bytes: &[u8], expected_hex: &str) -> Result<(), VerifyError> {
    let actual = sha256_hex(bytes);
    let expected = expected_hex.trim().to_ascii_lowercase();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(VerifyError::InvalidHash);
    }
    if actual == expected {
        Ok(())
    } else {
        Err(VerifyError::HashMismatch { expected, actual })
    }
}

/// Verify an Ed25519 signature over `version|sha256` with a base64 public key.
pub fn verify_signature(
    version: &str,
    sha256_hex: &str,
    signature_b64: &str,
    public_key_b64: &str,
) -> Result<(), VerifyError> {
    let key_bytes = BASE64
        .decode(public_key_b64.trim())
        .map_err(|_| VerifyError::InvalidPublicKey)?;
    let key: [u8; 32] = key_bytes
        .try_into()
        .map_err(|_| VerifyError::InvalidPublicKey)?;
    let key = VerifyingKey::from_bytes(&key).map_err(|_| VerifyError::InvalidPublicKey)?;

    let sig_bytes = BASE64
        .decode(signature_b64.trim())
        .map_err(|_| VerifyError::InvalidSignature)?;
    let sig: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| VerifyError::InvalidSignature)?;
    let sig = Signature::from_bytes(&sig);

    let statement = signature_statement(version, sha256_hex);
    key.verify(statement.as_bytes(), &sig)
        .map_err(|_| VerifyError::BadSignature)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    #[test]
    fn sha256_known_value() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn hash_verify_accepts_and_rejects() {
        let expected = sha256_hex(b"payload");
        assert!(verify_hash(b"payload", &expected).is_ok());
        assert!(matches!(
            verify_hash(b"tampered", &expected),
            Err(VerifyError::HashMismatch { .. })
        ));
        assert_eq!(
            verify_hash(b"payload", "xyz"),
            Err(VerifyError::InvalidHash)
        );
    }

    #[test]
    fn signature_roundtrip_and_version_binding() {
        let signing = SigningKey::from_bytes(&[7u8; 32]);
        let public = BASE64.encode(signing.verifying_key().to_bytes());
        let hash = sha256_hex(b"installer");
        let statement = signature_statement("0.2.0", &hash);
        let sig = BASE64.encode(signing.sign(statement.as_bytes()).to_bytes());

        assert!(verify_signature("0.2.0", &hash, &sig, &public).is_ok());
        // Same content published under a different version must not verify.
        assert_eq!(
            verify_signature("9.9.9", &hash, &sig, &public),
            Err(VerifyError::BadSignature)
        );
    }
}

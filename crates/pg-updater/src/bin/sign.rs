//! Release helper: Ed25519 key generation and update-manifest signing.
//!
//! Usage:
//!   pg-updater-sign keygen
//!   pg-updater-sign manifest <version> <notes-file> <out-dir> <base-url> <key-b64> <asset>...
//!
//! Each `<asset>` is `path@target`, e.g. `graphite-x86_64.exe@windows-x86_64`.
//! `--helper <path@target>` adds a signed self-replacement helper for that
//! target. For every asset the tool computes its SHA-256, signs
//! `version|sha256`, and writes a `latest.json` manifest into `<out-dir>`.

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use ed25519_dalek::{Signer, SigningKey};
use pg_error::{AppError, AppResult, ErrorCode};
use pg_updater::{InstallPlan, ReleaseAsset, UpdateManifest, signature_statement};
use rand_core::OsRng;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path};

fn invalid(message: impl Into<String>) -> AppError {
    AppError::new(ErrorCode::InvalidArgument, message)
}

fn update_error(message: impl Into<String>) -> AppError {
    AppError::new(ErrorCode::UpdateFailed, message)
}

fn sha256_file(path: &Path) -> AppResult<String> {
    let bytes = std::fs::read(path).map_err(|error| {
        update_error("cannot read asset")
            .with_source(error)
            .with_field("path", path.display().to_string())
    })?;
    let digest = Sha256::digest(&bytes);
    Ok(hex::encode(digest))
}

fn asset(
    spec: &str,
    base_url: &str,
    version: &str,
    key: &SigningKey,
) -> AppResult<(String, ReleaseAsset)> {
    let (path, target) = spec
        .split_once('@')
        .ok_or_else(|| invalid("asset spec must be path@target").with_field("spec", spec))?;
    let path = Path::new(path);
    let hash = sha256_file(path)?;
    let signature = BASE64.encode(
        key.sign(signature_statement(version, &hash).as_bytes())
            .to_bytes(),
    );
    let name = path
        .file_name()
        .ok_or_else(|| invalid("asset has no file name").with_field("spec", spec))?
        .to_string_lossy()
        .into_owned();
    let url = format!("{}/{}", base_url.trim_end_matches('/'), name);
    let size = std::fs::metadata(path)
        .map_err(|error| {
            update_error("cannot read asset metadata")
                .with_source(error)
                .with_field("path", path.display().to_string())
        })?
        .len();
    Ok((
        target.to_string(),
        ReleaseAsset {
            url,
            sha256: hash,
            size,
            name,
            signature,
        },
    ))
}

fn main() -> AppResult<()> {
    let mut args = std::env::args().skip(1);
    let command = args
        .next()
        .ok_or_else(|| invalid("usage: pg-updater-sign <keygen|manifest> ..."))?;
    match command.as_str() {
        "keygen" => {
            let key = SigningKey::generate(&mut OsRng);
            println!(
                "public_key_b64={}",
                BASE64.encode(key.verifying_key().to_bytes())
            );
            println!("private_key_b64={}", BASE64.encode(key.to_bytes()));
        }
        "manifest" => {
            let version = args.next().ok_or_else(|| invalid("missing version"))?;
            let notes_file = args.next().ok_or_else(|| invalid("missing notes file"))?;
            let out_dir = args.next().ok_or_else(|| invalid("missing out dir"))?;
            let base_url = args.next().ok_or_else(|| invalid("missing base url"))?;
            let key_b64 = args.next().ok_or_else(|| invalid("missing private key"))?;
            let notes = std::fs::read_to_string(&notes_file).map_err(|error| {
                update_error("cannot read notes file")
                    .with_source(error)
                    .with_field("path", notes_file.clone())
            })?;

            let key_bytes = BASE64
                .decode(key_b64.trim())
                .map_err(|error| invalid("invalid base64 private key").with_source(error))?;
            let key_array: [u8; 32] = key_bytes
                .try_into()
                .map_err(|_| invalid("bad private key length"))?;
            let key = SigningKey::from_bytes(&key_array);

            let mut helpers = BTreeMap::new();
            let mut platforms = BTreeMap::new();
            let mut pending_helper = false;
            for spec in args {
                if spec == "--helper" {
                    pending_helper = true;
                    continue;
                }
                let (target, asset) = asset(&spec, &base_url, &version, &key)?;
                if pending_helper {
                    if helpers.insert(target.clone(), asset).is_some() {
                        return Err(invalid("duplicate helper").with_field("target", target));
                    }
                    pending_helper = false;
                } else if platforms.insert(target.clone(), asset).is_some() {
                    return Err(invalid("duplicate asset").with_field("target", target));
                }
            }
            if pending_helper {
                return Err(invalid("--helper requires path@target"));
            }

            let install = helpers
                .into_iter()
                .next()
                .map(|(_, updater)| InstallPlan::SelfReplace { updater })
                .unwrap_or_default();
            let manifest = UpdateManifest {
                schema_version: pg_updater::MANIFEST_SCHEMA_VERSION,
                version,
                pub_date: String::new(),
                notes,
                platforms,
                install,
            };
            std::fs::create_dir_all(&out_dir).map_err(|error| {
                update_error("cannot create output directory")
                    .with_source(error)
                    .with_field("path", out_dir.clone())
            })?;
            let out = Path::new(&out_dir).join("latest.json");
            let json = serde_json::to_string_pretty(&manifest)
                .map_err(|error| update_error("cannot encode manifest").with_source(error))?;
            std::fs::write(&out, json).map_err(|error| {
                update_error("cannot write manifest")
                    .with_source(error)
                    .with_field("path", out.display().to_string())
            })?;
            println!("wrote {}", out.display());
        }
        other => {
            return Err(invalid("unknown command").with_field("command", other));
        }
    }
    Ok(())
}

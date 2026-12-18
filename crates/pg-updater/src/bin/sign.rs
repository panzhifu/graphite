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
use pg_updater::{InstallPlan, ReleaseAsset, UpdateManifest, signature_statement};
use rand_core::OsRng;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path};

fn sha256_file(path: &Path) -> std::io::Result<String> {
    let bytes = std::fs::read(path)?;
    let digest = Sha256::digest(&bytes);
    Ok(hex::encode(digest))
}

fn asset(
    spec: &str,
    base_url: &str,
    version: &str,
    key: &SigningKey,
) -> Result<(String, ReleaseAsset), Box<dyn std::error::Error>> {
    let (path, target) = spec
        .split_once('@')
        .ok_or("asset spec must be path@target")?;
    let path = Path::new(path);
    let hash = sha256_file(path)?;
    let signature = BASE64.encode(
        key.sign(signature_statement(version, &hash).as_bytes())
            .to_bytes(),
    );
    let name = path
        .file_name()
        .ok_or("asset has no file name")?
        .to_string_lossy()
        .into_owned();
    let url = format!("{}/{}", base_url.trim_end_matches('/'), name);
    let size = std::fs::metadata(path)?.len();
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

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let command = args
        .next()
        .ok_or("usage: pg-updater-sign <keygen|manifest> ...")?;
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
            let version = args.next().ok_or("missing version")?;
            let notes_file = args.next().ok_or("missing notes file")?;
            let out_dir = args.next().ok_or("missing out dir")?;
            let base_url = args.next().ok_or("missing base url")?;
            let key_b64 = args.next().ok_or("missing private key")?;
            let notes = std::fs::read_to_string(&notes_file)?;

            let key_bytes = BASE64.decode(key_b64.trim())?;
            let key_array: [u8; 32] = key_bytes.try_into().map_err(|_| "bad private key length")?;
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
                        return Err(format!("duplicate helper for {target}").into());
                    }
                    pending_helper = false;
                } else if platforms.insert(target.clone(), asset).is_some() {
                    return Err(format!("duplicate asset for {target}").into());
                }
            }
            if pending_helper {
                return Err("--helper requires path@target".into());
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
            std::fs::create_dir_all(&out_dir)?;
            let out = Path::new(&out_dir).join("latest.json");
            std::fs::write(&out, serde_json::to_string_pretty(&manifest)?)?;
            println!("wrote {}", out.display());
        }
        other => return Err(format!("unknown command: {other}").into()),
    }
    Ok(())
}

//! Verify every asset signature in a release manifest against a public key.
//!
//! Usage:
//!   cargo run -p pg-updater --example verify_manifest -- <manifest.json> <public_key_b64>
//!
//! Exits non-zero if any signature is invalid, malformed, or the manifest
//! cannot be parsed.

use pg_updater::{UpdateManifest, verify_signature};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 {
        eprintln!("usage: verify_manifest <manifest.json> <public_key_b64>");
        std::process::exit(2);
    }
    let bytes = match std::fs::read(&args[1]) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("cannot read {}: {error}", args[1]);
            std::process::exit(2);
        }
    };
    let manifest = match UpdateManifest::from_json(&bytes) {
        Ok(manifest) => manifest,
        Err(error) => {
            eprintln!("invalid manifest: {error}");
            std::process::exit(2);
        }
    };

    let mut failed = false;
    for (target, asset) in &manifest.platforms {
        match verify_signature(&manifest.version, &asset.sha256, &asset.signature, &args[2]) {
            Ok(()) => println!("{target}: signature valid"),
            Err(error) => {
                println!("{target}: signature INVALID: {error}");
                failed = true;
            }
        }
    }
    if failed {
        std::process::exit(1);
    }
}

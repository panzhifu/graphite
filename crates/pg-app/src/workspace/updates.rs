//! Update state machine and host-side orchestration for `pg-app`.
//!
//! Network work runs on GPUI's background executor; only result publication
//! happens on the foreground. No GPUI types leak into `pg-updater`.

use gpui_kit::Context;
use pg_config::ConfigStore;
use pg_updater::{CachedUpdate, ReleaseAsset, UpdateCheck, fetch_and_verify, verified_cached};
use std::path::PathBuf;

use crate::workspace::Workspace;

/// Stable target key for the running platform, matching manifest keys.
pub(crate) fn target_key() -> String {
    pg_updater::target_key(std::env::consts::OS, std::env::consts::ARCH)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UpdatePhase {
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading(u64, Option<u64>),
    Ready,
    Installing,
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UpdateState {
    pub phase: UpdatePhase,
    pub version: String,
    pub notes: String,
    /// Asset for the available version, kept so the download step has it.
    pub asset: Option<ReleaseAsset>,
    pub cached: Option<CachedUpdate>,
}

impl Default for UpdateState {
    fn default() -> Self {
        Self {
            phase: UpdatePhase::Idle,
            version: String::new(),
            notes: String::new(),
            asset: None,
            cached: None,
        }
    }
}

fn cache_dir() -> PathBuf {
    pg_config::FileConfigStore::with_default_directory()
        .path()
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("updates")
}

impl Workspace {
    /// Start a background update check. Safe to call repeatedly; each call
    /// supersedes the previous status.
    pub(crate) fn check_updates(&mut self, cx: &mut Context<Self>) {
        let config = self.config.update.clone();
        if config.manifest_url.is_empty() {
            self.update.phase =
                UpdatePhase::Error(crate::i18n::ui().update_not_configured.to_string());
            cx.notify();
            return;
        }
        self.update.phase = UpdatePhase::Checking;
        cx.notify();
        let manifest_url = config.manifest_url.clone();
        let public_key = config.public_key.clone();
        cx.spawn(async move |weak, cx| {
            let url = manifest_url.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    pg_updater::check_for_update(&url, env!("CARGO_PKG_VERSION"), &target_key())
                })
                .await;
            let _ = weak.update(cx, |w, cx| {
                match result {
                    Ok(UpdateCheck::UpToDate) => {
                        w.update.phase = UpdatePhase::UpToDate;
                        w.update.asset = None;
                    }
                    Ok(UpdateCheck::Available {
                        version,
                        notes,
                        asset,
                    }) => {
                        let cached = verified_cached(&version, &asset, &public_key, &cache_dir());
                        w.update.version = version;
                        w.update.notes = notes;
                        w.update.asset = Some(asset);
                        w.update.cached = cached.clone();
                        w.update.phase = if cached.is_some() {
                            UpdatePhase::Ready
                        } else {
                            UpdatePhase::Available
                        };
                    }
                    Err(error) => {
                        w.update.phase = UpdatePhase::Error(error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Download and verify the available update into the cache.
    pub(crate) fn download_update(&mut self, cx: &mut Context<Self>) {
        let version = self.update.version.clone();
        let Some(asset) = self.update.asset.clone() else {
            return;
        };
        self.update.phase = UpdatePhase::Downloading(0, Some(asset.size));
        cx.notify();
        let public_key = self.config.update.public_key.clone();
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    fetch_and_verify(&version, &asset, &public_key, &cache_dir(), |_| {})
                })
                .await;
            let _ = weak.update(cx, |w, cx| {
                match result {
                    Ok(cached) => {
                        w.update.cached = Some(cached);
                        w.update.phase = UpdatePhase::Ready;
                    }
                    Err(error) => {
                        w.update.phase = UpdatePhase::Error(error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Open the verified installer in the OS shell. Installation is left to
    /// the platform installer (semi-automatic by design).
    pub(crate) fn install_update(&self, cx: &mut Context<Self>) -> Result<(), String> {
        let cached = self
            .update
            .cached
            .as_ref()
            .ok_or_else(|| crate::i18n::ui().update_no_download.to_string())?;
        let path = cached.path.clone();
        cx.spawn(async move |weak, cx| {
            let _ = open_path(&path);
            let _ = weak.update(cx, |w, cx| {
                w.update.phase = UpdatePhase::Installing;
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }
}

fn open_path(path: &std::path::Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("cmd")
            .arg("/C")
            .arg("start")
            .arg("")
            .arg(path)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

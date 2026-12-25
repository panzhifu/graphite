//! Update state machine and host-side orchestration for `graphite-company`.
//!
//! Network work runs on GPUI's background executor; only result publication
//! happens on the foreground. No GPUI types leak into `pg-updater`.

use crate::ui_error::UiError;
use gpui_kit::Context;
use pg_config::ConfigStore;
use pg_error::{AppError, AppResult, ErrorCode};
use pg_updater::{
    CachedUpdate, InstallPlan, ReleaseAsset, UpdateCheck, fetch_and_verify, verified_cached,
};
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
    Staging,
    Ready,
    Installing,
    Replacing,
    Error(UiError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UpdateState {
    pub phase: UpdatePhase,
    checked_feed: Option<pg_config::UpdateConfig>,
    pub version: String,
    pub notes: String,
    /// Asset for the available version, kept so the download step has it.
    pub asset: Option<ReleaseAsset>,
    pub cached: Option<CachedUpdate>,
    /// Installation strategy supplied by the manifest.
    pub install: Option<InstallPlan>,
    /// Verified self-replacement helper, when the manifest requires one.
    pub helper: Option<CachedUpdate>,
}

impl Default for UpdateState {
    fn default() -> Self {
        Self {
            phase: UpdatePhase::Idle,
            checked_feed: None,
            version: String::new(),
            notes: String::new(),
            asset: None,
            cached: None,
            install: None,
            helper: None,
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
        .join(env!("CARGO_PKG_NAME"))
}

pub(crate) fn is_update_busy(phase: &UpdatePhase) -> bool {
    matches!(
        phase,
        UpdatePhase::Checking
            | UpdatePhase::Downloading(_, _)
            | UpdatePhase::Staging
            | UpdatePhase::Installing
            | UpdatePhase::Replacing
    )
}

fn product_feed(config: &pg_config::UpdateConfig) -> bool {
    let url = config
        .manifest_url
        .trim()
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .trim_end_matches('/');
    !url.is_empty()
        && ![target_key().as_str(), "linux-x86_64", "windows-x86_64"]
            .iter()
            .any(|target| {
                url.eq_ignore_ascii_case(&pg_config::model::default_update_manifest_url(target))
            })
}

fn same_feed(checked: Option<&pg_config::UpdateConfig>, current: &pg_config::UpdateConfig) -> bool {
    checked.is_some_and(|previous| {
        previous.manifest_url == current.manifest_url
            && previous.public_key == current.public_key
            && product_feed(current)
    })
}

fn needs_helper(install: &Option<InstallPlan>) -> bool {
    matches!(install, Some(InstallPlan::SelfReplace { .. }))
}

impl Workspace {
    /// Start a background update check. Calls while another update operation
    /// is running are ignored.
    pub(crate) fn check_updates(&mut self, cx: &mut Context<Self>) {
        if is_update_busy(&self.update.phase) {
            return;
        }
        let config = self.config.update.clone();
        self.update = UpdateState::default();
        if !product_feed(&config) {
            self.update.phase = UpdatePhase::Error(UiError::local(ErrorCode::UpdateFailed));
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
                if !same_feed(Some(&config), &w.config.update) {
                    w.update = UpdateState::default();
                    cx.notify();
                    return;
                }
                match result {
                    Ok(UpdateCheck::UpToDate) => {
                        w.update.phase = UpdatePhase::UpToDate;
                        w.update.asset = None;
                        w.update.cached = None;
                        w.update.helper = None;
                    }
                    Ok(UpdateCheck::Available {
                        version,
                        notes,
                        asset,
                        install,
                    }) => {
                        let cached = verified_cached(&version, &asset, &public_key, &cache_dir());
                        let helper = match install.as_ref() {
                            InstallPlan::SelfReplace { updater } => {
                                verified_cached(&version, updater, &public_key, &cache_dir())
                            }
                            InstallPlan::Open => None,
                        };
                        let ready = cached.is_some()
                            && (!needs_helper(&Some(install.as_ref().clone())) || helper.is_some());
                        w.update.checked_feed = Some(config);
                        w.update.version = version;
                        w.update.notes = notes;
                        w.update.asset = Some(asset);
                        w.update.cached = cached;
                        w.update.helper = helper;
                        w.update.install = Some(*install);
                        w.update.phase = if ready {
                            UpdatePhase::Ready
                        } else {
                            UpdatePhase::Available
                        };
                    }
                    Err(error) => {
                        w.update.phase = UpdatePhase::Error(UiError::from(error));
                    }
                }
                cx.notify();
                if w.config.update.auto_download && w.update.phase == UpdatePhase::Available {
                    w.download_update(cx);
                } else if w.config.update.auto_install && w.update.phase == UpdatePhase::Ready {
                    let _ = w.install_update(cx);
                }
            });
        })
        .detach();
    }

    /// Download and verify the available update into the cache.
    pub(crate) fn download_update(&mut self, cx: &mut Context<Self>) {
        if is_update_busy(&self.update.phase) {
            return;
        }
        if !same_feed(self.update.checked_feed.as_ref(), &self.config.update) {
            self.update = UpdateState::default();
            cx.notify();
            return;
        }
        let version = self.update.version.clone();
        let Some(asset) = self.update.asset.clone() else {
            return;
        };
        let install = self.update.install.clone().unwrap_or_default();
        let helper_asset = match &install {
            InstallPlan::SelfReplace { updater } => Some(updater.clone()),
            InstallPlan::Open => None,
        };
        self.update.phase = UpdatePhase::Downloading(0, Some(asset.size));
        cx.notify();
        let public_key = self.config.update.public_key.clone();
        cx.spawn(async move |weak, cx| {
            let dir = cache_dir();
            let app_result = cx
                .background_executor()
                .spawn({
                    let version = version.clone();
                    let asset = asset.clone();
                    let public_key = public_key.clone();
                    let dir = dir.clone();
                    async move { fetch_and_verify(&version, &asset, &public_key, &dir, |_| {}) }
                })
                .await;
            let helper_result = match helper_asset {
                Some(updater) => {
                    let _ = weak.update(cx, |w, cx| {
                        w.update.phase = UpdatePhase::Staging;
                        cx.notify();
                    });
                    Some(
                        cx.background_executor()
                            .spawn({
                                let version = version.clone();
                                let public_key = public_key.clone();
                                let dir = dir.clone();
                                async move {
                                    fetch_and_verify(&version, &updater, &public_key, &dir, |_| {})
                                }
                            })
                            .await,
                    )
                }
                None => None,
            };
            let _ = weak.update(cx, |w, cx| {
                if !same_feed(w.update.checked_feed.as_ref(), &w.config.update) {
                    w.update = UpdateState::default();
                    cx.notify();
                    return;
                }
                match (app_result, helper_result) {
                    (Ok(cached), None) => {
                        w.update.cached = Some(cached);
                        w.update.helper = None;
                        w.update.phase = UpdatePhase::Ready;
                    }
                    (Ok(cached), Some(Ok(helper))) => {
                        w.update.cached = Some(cached);
                        w.update.helper = Some(helper);
                        w.update.phase = UpdatePhase::Ready;
                    }
                    (Err(error), _) | (_, Some(Err(error))) => {
                        w.update.phase = UpdatePhase::Error(UiError::from(error));
                    }
                }
                cx.notify();
                if w.config.update.auto_install && w.update.phase == UpdatePhase::Ready {
                    let _ = w.install_update(cx);
                }
            });
        })
        .detach();
    }

    /// Install a verified update. Legacy manifests open the downloaded asset;
    /// signed self-replace manifests launch a helper that replaces it silently.
    pub(crate) fn install_update(&mut self, cx: &mut Context<Self>) -> AppResult<()> {
        if is_update_busy(&self.update.phase) {
            return Ok(());
        }
        if !same_feed(self.update.checked_feed.as_ref(), &self.config.update) {
            self.update = UpdateState::default();
            cx.notify();
            return Err(AppError::new(
                ErrorCode::UpdateFailed,
                "update source unavailable or changed",
            ));
        }
        let cached = self
            .update
            .cached
            .as_ref()
            .ok_or_else(|| AppError::new(ErrorCode::UpdateFailed, "no downloaded update"))?
            .clone();
        let version = self.update.version.clone();
        let install = self.update.install.clone().unwrap_or_default();
        self.update.phase = UpdatePhase::Installing;
        cx.notify();

        match install {
            InstallPlan::Open => {
                let path = cached.path;
                cx.spawn(async move |weak, cx| {
                    let result = open_path(&path);
                    let _ = weak.update(cx, |w, cx| {
                        w.update.phase = match result {
                            Ok(()) => UpdatePhase::Installing,
                            Err(error) => UpdatePhase::Error(UiError::from(error)),
                        };
                        cx.notify();
                    });
                })
                .detach();
                Ok(())
            }
            InstallPlan::SelfReplace { updater } => {
                let helper = self
                    .update
                    .helper
                    .as_ref()
                    .ok_or_else(|| {
                        AppError::new(
                            ErrorCode::UpdateFailed,
                            "verified updater helper is missing",
                        )
                    })?
                    .clone();
                let current = std::env::current_exe().map_err(|error| {
                    AppError::new(ErrorCode::UpdateFailed, "cannot locate running exe")
                        .with_source(error)
                })?;
                let mut command = std::process::Command::new(&helper.path);
                command
                    .arg(std::process::id().to_string())
                    .arg(&current)
                    .arg(&cached.path)
                    .arg(&version)
                    .arg(&updater.sha256)
                    .arg("1");
                #[cfg(target_os = "windows")]
                {
                    use std::os::windows::process::CommandExt;
                    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                    command.creation_flags(CREATE_NO_WINDOW);
                }
                command.spawn().map_err(|error| {
                    AppError::new(ErrorCode::UpdateFailed, "cannot start updater helper")
                        .with_source(error)
                })?;
                self.update.phase = UpdatePhase::Replacing;
                cx.notify();
                Ok(())
            }
        }
    }
}

fn open_path(path: &std::path::Path) -> AppResult<()> {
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
            .map_err(|error| {
                AppError::new(ErrorCode::UpdateFailed, "cannot open downloaded update")
                    .with_source(error)
            })
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|error| {
                AppError::new(ErrorCode::UpdateFailed, "cannot open downloaded update")
                    .with_source(error)
            })
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|error| {
                AppError::new(ErrorCode::UpdateFailed, "cannot open downloaded update")
                    .with_source(error)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_feed_cannot_stage_a_product_update() {
        let mut config = pg_config::UpdateConfig::default();
        assert!(!product_feed(&config));
        for target in ["windows-x86_64", "linux-x86_64"] {
            config.manifest_url = format!(
                " {}?test=1 ",
                pg_config::model::default_update_manifest_url(target)
            );
            assert!(!same_feed(Some(&config), &config));
        }
        config.manifest_url.clear();
        assert!(!product_feed(&config));
    }

    #[test]
    fn explicit_feed_must_still_match_when_downloading_or_installing() {
        let config = pg_config::UpdateConfig {
            manifest_url: "https://updates.example.invalid/product.json".into(),
            ..Default::default()
        };
        assert!(product_feed(&config));
        assert!(!same_feed(None, &config));
        assert!(same_feed(Some(&config), &config));
        let mut changed = config.clone();
        changed.public_key.push('x');
        assert!(!same_feed(Some(&config), &changed));
        changed = config.clone();
        changed.manifest_url.push_str("?change=1");
        assert!(!same_feed(Some(&config), &changed));
        assert!(!same_feed(
            Some(&config),
            &pg_config::UpdateConfig::default()
        ));
    }

    #[test]
    fn busy_phases_block_new_update_operations() {
        assert!(!is_update_busy(&UpdatePhase::Idle));
        assert!(!is_update_busy(&UpdatePhase::Available));
        assert!(is_update_busy(&UpdatePhase::Checking));
        assert!(is_update_busy(&UpdatePhase::Downloading(1, Some(2))));
        assert!(is_update_busy(&UpdatePhase::Staging));
        assert!(is_update_busy(&UpdatePhase::Installing));
        assert!(is_update_busy(&UpdatePhase::Replacing));
    }

    #[test]
    fn self_replace_plan_requires_helper() {
        let updater = ReleaseAsset {
            url: String::new(),
            sha256: String::new(),
            size: 0,
            name: String::new(),
            signature: String::new(),
        };
        assert!(!needs_helper(&None));
        assert!(!needs_helper(&Some(InstallPlan::Open)));
        assert!(needs_helper(&Some(InstallPlan::SelfReplace { updater })));
    }
}

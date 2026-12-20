//! About page on gpui-kit's Settings component: version/platform info,
//! automatic update preferences, and the update controls.

use gpui_kit::{
    App, Context, ParentElement, SharedString, Styled, WeakEntity,
    assets::IconName,
    component::{
        ActiveTheme,
        button::{Button, ButtonVariants as _},
        h_flex,
        setting::{SettingField, SettingGroup, SettingItem, SettingPage},
    },
    div,
};
use std::sync::Arc;

use super::updates::{self, UpdatePhase as Phase};
use crate::workspace::Workspace;

impl Workspace {
    pub(crate) fn about_page(&self, weak: &WeakEntity<Self>) -> SettingPage {
        let ui = crate::i18n::ui();
        let version = env!("CARGO_PKG_VERSION").to_string();
        let platform = updates::target_key();
        let status = update_status_text(&self.update.phase, &self.update.version);
        let tone = status_tone(&self.update.phase);

        let actions_weak = weak.clone();
        let actions = SettingItem::render(move |_, _, _| {
            let mut row = h_flex().w_full().gap_2();
            row = row.child(update_button(
                "update-check",
                ui.update_check,
                IconName::RefreshCw,
                true,
                &actions_weak,
                |w, cx| w.check_updates(cx),
            ));
            match tone {
                StatusTone::Available => {
                    row = row.child(update_button(
                        "update-download",
                        ui.update_download,
                        IconName::Download,
                        false,
                        &actions_weak,
                        |w, cx| w.download_update(cx),
                    ));
                }
                StatusTone::Ready => {
                    row = row.child(update_button(
                        "update-install",
                        ui.update_install,
                        IconName::CircleCheck,
                        true,
                        &actions_weak,
                        |w, cx| {
                            let _ = w.install_update(cx);
                        },
                    ));
                }
                _ => {}
            }
            row
        });

        let notes = if self.update.notes.is_empty() {
            None
        } else {
            Some(self.update.notes.clone())
        };
        let mut page = SettingPage::new(ui.settings_about)
            .description(ui.about_blurb)
            .groups([
                SettingGroup::new().title(ui.about_app_group).items([
                    read_only_item(ui.about_version, version),
                    read_only_item(ui.about_platform, platform),
                ]),
                SettingGroup::new()
                    .title(ui.about_updates_group)
                    .description(ui.about_updates_hint)
                    .items([
                        auto_update_item(weak, AutoUpdateSetting::Check),
                        auto_update_item(weak, AutoUpdateSetting::Download),
                        auto_update_item(weak, AutoUpdateSetting::Install),
                        status_item(ui.update_status, status, tone),
                        actions,
                    ]),
            ]);
        if let Some(notes) = notes {
            page = page.group(
                SettingGroup::new()
                    .title(ui.update_release_notes)
                    .item(read_only_item(ui.update_release_notes, notes)),
            );
        }
        page
    }
}

fn read_only_item(label: &'static str, value: String) -> SettingItem {
    SettingItem::new(
        label,
        SettingField::render(move |_, _, cx| {
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(value.clone())
        }),
    )
}

fn status_item(label: &'static str, value: String, tone: StatusTone) -> SettingItem {
    SettingItem::new(
        label,
        SettingField::render(move |_, _, cx| {
            let color = match tone {
                StatusTone::Neutral => cx.theme().muted_foreground,
                StatusTone::Pending => cx.theme().accent,
                StatusTone::Success | StatusTone::Ready => cx.theme().success,
                StatusTone::Available => cx.theme().warning,
                StatusTone::Error => cx.theme().danger,
            };
            div().text_sm().text_color(color).child(value.clone())
        }),
    )
}

#[derive(Clone, Copy)]
enum AutoUpdateSetting {
    Check,
    Download,
    Install,
}

fn auto_update_item(weak: &WeakEntity<Workspace>, setting: AutoUpdateSetting) -> SettingItem {
    let read_weak = weak.clone();
    let write_weak = weak.clone();
    let (label, hint) = match setting {
        AutoUpdateSetting::Check => (
            crate::i18n::ui().update_auto_check,
            crate::i18n::ui().update_auto_check_hint,
        ),
        AutoUpdateSetting::Download => (
            crate::i18n::ui().update_auto_download,
            crate::i18n::ui().update_auto_download_hint,
        ),
        AutoUpdateSetting::Install => (
            crate::i18n::ui().update_auto_install,
            crate::i18n::ui().update_auto_install_hint,
        ),
    };
    SettingItem::new(
        label,
        SettingField::switch(
            move |cx: &App| {
                read_weak
                    .read_with(cx, |w, _| read_auto_update(&w.config.update, setting))
                    .unwrap_or(false)
            },
            move |value: bool, cx: &mut App| {
                let result = pg_config::update(
                    &pg_config::FileConfigStore::with_default_directory(),
                    |config| write_auto_update(&mut config.update, setting, value),
                );
                let _ = write_weak.update(cx, |w, cx| {
                    match result {
                        Ok(updated) => {
                            w.config.update = updated.update;
                            w.error = None;
                        }
                        Err(error) => w.error = Some(crate::ui_error::UiError::from(error)),
                    }
                    cx.notify();
                });
                cx.refresh_windows();
            },
        ),
    )
    .description(hint)
}

fn read_auto_update(config: &pg_config::UpdateConfig, setting: AutoUpdateSetting) -> bool {
    match setting {
        AutoUpdateSetting::Check => config.auto_check,
        AutoUpdateSetting::Download => config.auto_download,
        AutoUpdateSetting::Install => config.auto_install,
    }
}

fn write_auto_update(
    config: &mut pg_config::UpdateConfig,
    setting: AutoUpdateSetting,
    value: bool,
) {
    match setting {
        AutoUpdateSetting::Check => {
            config.auto_check = value;
            if !value {
                config.auto_download = false;
                config.auto_install = false;
            }
        }
        AutoUpdateSetting::Download => {
            config.auto_download = value;
            if !value {
                config.auto_install = false;
            }
        }
        AutoUpdateSetting::Install => config.auto_install = value,
    }
}

fn update_status_text(phase: &Phase, version: &str) -> String {
    let ui = crate::i18n::ui();
    match phase {
        Phase::Idle => ui.update_idle.to_string(),
        Phase::Checking => ui.update_checking.to_string(),
        Phase::UpToDate => ui.update_up_to_date.to_string(),
        Phase::Available => format!("{} {}", ui.update_available, version),
        Phase::Downloading(received, total) => match total {
            Some(total) if *total > 0 => format!(
                "{} {}%",
                ui.update_downloading,
                (*received * 100 / *total).min(100)
            ),
            _ => format!("{} {}", ui.update_downloading, received),
        },
        Phase::Staging | Phase::Installing | Phase::Replacing => ui.update_installing.to_string(),
        Phase::Ready => format!("{} {}", ui.update_ready, version),
        Phase::Error(error) => error.message(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StatusTone {
    Neutral,
    Pending,
    Success,
    Available,
    Ready,
    Error,
}

fn status_tone(phase: &Phase) -> StatusTone {
    match phase {
        Phase::Idle => StatusTone::Neutral,
        Phase::Checking
        | Phase::Downloading(_, _)
        | Phase::Staging
        | Phase::Installing
        | Phase::Replacing => StatusTone::Pending,
        Phase::UpToDate => StatusTone::Success,
        Phase::Available => StatusTone::Available,
        Phase::Ready => StatusTone::Ready,
        Phase::Error(_) => StatusTone::Error,
    }
}

fn update_button<F>(
    id: &'static str,
    label: &'static str,
    icon: IconName,
    primary: bool,
    weak: &WeakEntity<Workspace>,
    action: F,
) -> Button
where
    F: Fn(&mut Workspace, &mut Context<Workspace>) + Send + Sync + 'static,
{
    let weak = weak.clone();
    let action = Arc::new(action);
    let button = if primary {
        Button::new(id).primary()
    } else {
        Button::new(id).outline()
    };
    button
        .icon(icon)
        .label(SharedString::from(label))
        .on_click(move |_, _, cx| {
            let weak = weak.clone();
            let action = action.clone();
            let _ = weak.update(cx, |w, cx| action(w, cx));
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_phase_maps_to_status_tone() {
        assert_eq!(status_tone(&Phase::Idle), StatusTone::Neutral);
        assert_eq!(status_tone(&Phase::Checking), StatusTone::Pending);
        assert_eq!(status_tone(&Phase::UpToDate), StatusTone::Success);
        assert_eq!(status_tone(&Phase::Available), StatusTone::Available);
        assert_eq!(status_tone(&Phase::Ready), StatusTone::Ready);
        assert_eq!(
            status_tone(&Phase::Error(crate::ui_error::UiError::local(
                pg_error::ErrorCode::UpdateFailed
            ))),
            StatusTone::Error
        );
    }

    #[test]
    fn disabling_auto_download_disables_install() {
        let mut config = pg_config::UpdateConfig {
            auto_install: true,
            ..Default::default()
        };
        write_auto_update(&mut config, AutoUpdateSetting::Download, false);
        assert!(!config.auto_download);
        assert!(!config.auto_install);
    }
}

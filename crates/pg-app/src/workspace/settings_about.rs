//! About page on gpui-kit's Settings component: version/platform info and
//! the update controls (check, download, install).

use gpui_kit::{
    ParentElement, SharedString, Styled, WeakEntity,
    component::{
        button::{Button, ButtonVariants as _},
        setting::{SettingGroup, SettingItem, SettingPage},
    },
    div,
};
use std::sync::Arc;

use super::updates::{self, UpdatePhase as Phase};
use crate::workspace::Workspace;

impl Workspace {
    pub(crate) fn about_page(&self, weak: &WeakEntity<Self>) -> SettingPage {
        let ui = crate::i18n::ui();
        let version = format!("{} {}", ui.about_version, env!("CARGO_PKG_VERSION"));
        let platform = format!("{} {}", ui.about_platform, updates::target_key());
        let status = update_status_text(&self.update.phase, &self.update.version);

        let info = SettingItem::render(move |_, _, _| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().child(version.clone()))
                .child(div().child(platform.clone()))
                .child(div().text_xs().child(ui.about_blurb))
        });

        let status_row = {
            let status = status.clone();
            SettingItem::render(move |_, _, _| div().child(status.clone()))
        };

        let check = action_button("update-check", ui.update_check, weak, |w, cx| {
            w.check_updates(cx);
        });
        let download = action_button("update-download", ui.update_download, weak, |w, cx| {
            w.download_update(cx);
        });
        let install = action_button("update-install", ui.update_install, weak, |w, cx| {
            let _ = w.install_update(cx);
        });

        let mut actions = SettingGroup::new().item(check);
        match &self.update.phase {
            Phase::Available => actions = actions.item(download),
            Phase::Ready => actions = actions.item(install),
            _ => {}
        }

        let notes = if self.update.notes.is_empty() {
            String::new()
        } else {
            format!("{}\n{}", ui.update_notes, self.update.notes)
        };
        let notes_row = {
            let notes = notes.clone();
            SettingItem::render(move |_, _, _| div().text_xs().child(notes.clone()))
        };

        SettingPage::new(ui.settings_about).groups([
            SettingGroup::new().items([info, status_row]),
            actions,
            SettingGroup::new().item(notes_row),
        ])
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
        Phase::Ready => format!("{} {}", ui.update_ready, version),
        Phase::Installing => ui.update_installing.to_string(),
        Phase::Error(error) => format!("{}: {}", ui.update_error, error),
    }
}

fn action_button<F>(
    id: &'static str,
    label: &'static str,
    weak: &WeakEntity<Workspace>,
    action: F,
) -> SettingItem
where
    F: Fn(&mut Workspace, &mut gpui_kit::Context<Workspace>) + Send + Sync + 'static,
{
    let weak = weak.clone();
    let action = Arc::new(action);
    SettingItem::render(move |_, _, _| {
        let weak = weak.clone();
        let action = action.clone();
        div().child(
            Button::new(id)
                .ghost()
                .child(SharedString::from(label))
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |w, cx| action(w, cx));
                }),
        )
    })
}

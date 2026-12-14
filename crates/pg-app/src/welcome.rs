//! Start-up navigation page: a welcome overlay with project entry points and
//! a list of recent projects.

use crate::app_state::AppState;
use gpui_kit::{
    App, ClickEvent, Entity, IntoElement, RenderOnce, Window,
    assets::IconName,
    component::{
        ActiveTheme, Icon,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    div,
    prelude::*,
    px,
};

/// Render the welcome overlay. Buttons act on the shared [`AppState`] and
/// dismiss the overlay when an entry is chosen.
#[derive(IntoElement)]
pub(super) struct WelcomePage {
    state: Entity<AppState>,
}

impl WelcomePage {
    pub(super) fn new(state: Entity<AppState>) -> Self {
        Self { state }
    }
}

impl RenderOnce for WelcomePage {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let surface = cx.theme().background;
        let recent = self.state.read(cx).recent_projects();
        let state = self.state;
        let dismiss_state = state.clone();

        div()
            .id("welcome-scrim")
            .absolute()
            .inset_0()
            .flex()
            .justify_center()
            .items_center()
            .overflow_hidden()
            // Translucent scrim: the canvas shows faintly behind the card.
            .bg(gpui_kit::hsla(0.0, 0.0, 0.0, 0.45))
            // Clicking the empty scrim dismisses the welcome overlay.
            .on_click(move |_: &ClickEvent, _window, cx| {
                dismiss_state.update(cx, |state, _| state.close_welcome());
            })
            .child(
                div()
                    .id("welcome-card")
                    .on_click(|_: &ClickEvent, _, cx| cx.stop_propagation())
                    .child(
                        v_flex()
                    .w(px(960.0))
                    .rounded(px(14.0))
                    .border_1()
                    .border_color(border)
                    .bg(surface)
                    .p(px(48.0))
                    .gap_4()
                    // Brand + version.
                    .child(
                        h_flex()
                            .items_end()
                            .gap_3()
                            .child(
                                div()
                                    .text_size(px(40.0))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .child("Graphite"),
                            )
                            .child(
                                div()
                                    .mb_1()
                                    .px_2()
                                    .rounded(px(6.0))
                                    .border_1()
                                    .border_color(border)
                                    .text_sm()
                                    .text_color(muted)
                                    .child(VERSION),
                            )
                            .child(div().flex_1())
                            .child(crate::i18n::switch_button("welcome-language")),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child(crate::i18n::ui().drag_window),
                    )
                    // Notice card.
                    .child(
                        div()
                            .mt_2()
                            .w_full()
                            .rounded(px(10.0))
                            .border_1()
                            .border_color(border)
                            .p_4()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        Icon::new(IconName::Bell).text_color(cx.theme().accent),
                                    )
                                    .child(div().text_sm().child(crate::i18n::ui().welcome)),
                            )
                            .child(
                                div()
                                    .mt_2()
                                    .pl_6()
                                    .text_sm()
                                    .text_color(muted)
                                    .child(crate::i18n::ui().start_tip),
                            ),
                    )
                    // Entry grid: three columns.
                    .child(
                        h_flex()
                            .mt_3()
                            .w_full()
                            .gap_8()
                            .child(entry_column(
                                vec![
                                    (crate::i18n::ui().guide, IconName::BookOpen, None, EntryAction::None),
                                    (
                                        crate::i18n::ui().recent,
                                        IconName::FolderClock,
                                        Some("Shift + #"),
                                        EntryAction::OpenRecent,
                                    ),
                                ],
                                state.clone(),
                                muted,
                            ))
                            .child(entry_column(
                                vec![
                                    (
                                        crate::i18n::ui().draft,
                                        IconName::FilePlus,
                                        Some("Ctrl + N"),
                                        EntryAction::New,
                                    ),
                                    (
                                        crate::i18n::ui().open,
                                        IconName::FolderOpen,
                                        Some("Ctrl + O"),
                                        EntryAction::Open,
                                    ),
                                ],
                                state.clone(),
                                muted,
                            ))
                            .child(entry_column(
                                vec![
                                    (crate::i18n::ui().settings, IconName::Settings, None, EntryAction::None),
                                    (crate::i18n::ui().about, IconName::Info, None, EntryAction::None),
                                    (crate::i18n::ui().website, IconName::Globe, None, EntryAction::None),
                                ],
                                state.clone(),
                                muted,
                            )),
                    )
                    // Recent projects.
                    .child(
                        v_flex()
                            .mt_4()
                            .w_full()
                            .gap_1()
                            .children(recent.into_iter().map(|project| {
                                let id = project.id;
                                let s = state.clone();
                                Button::new(format!("recent-project-{}", id))
                                    .ghost()
                                    .icon(IconName::FileText)
                                    .child(project.name)
                                    .on_click(move |_, _, cx| {
                                        s.update(cx, |app, _| {
                                            if let Err(error) = app.open_project(id) {
                                                log::warn!(target: "graphite", "open project failed: {error}");
                                            }
                                            app.close_welcome();
                                        });
                                    })
                            })),
                    ),
                    )
            )
    }
}

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Copy)]
enum EntryAction {
    None,
    New,
    OpenRecent,
    Open,
}

fn entry_column(
    entries: Vec<(&'static str, IconName, Option<&'static str>, EntryAction)>,
    state: Entity<AppState>,
    muted: gpui_kit::Hsla,
) -> gpui_kit::AnyElement {
    v_flex()
        .flex_1()
        .gap_1()
        .children(entries.into_iter().map(|(label, icon, shortcut, action)| {
            let s = state.clone();
            Button::new(format!("welcome-entry-{}", label))
                .ghost()
                .icon(icon)
                .child(label)
                .when_some(shortcut, |this, text| {
                    this.child(div().text_xs().text_color(muted).child(text))
                })
                .on_click(move |_, _, cx| {
                    s.update(cx, |app, _| {
                        match action {
                            EntryAction::New => {
                                if let Err(error) = app.create_project(crate::i18n::ui().new_project) {
                                    log::warn!(target: "graphite", "create project failed: {error}");
                                }
                            }
                            EntryAction::Open | EntryAction::OpenRecent => {
                                if let Some(id) = app.recent_projects().first().map(|p| p.id)
                                    && let Err(error) = app.open_project(id)
                                {
                                    log::warn!(target: "graphite", "open project failed: {error}");
                                }
                            }
                            EntryAction::None => {}
                        }
                        app.close_welcome();
                    });
                })
                .into_any_element()
        }))
        .into_any()
}

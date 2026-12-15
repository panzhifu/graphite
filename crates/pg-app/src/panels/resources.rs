//! Resource panel: lists content-addressed assets in the open document and
//! lets the user place media nodes referencing a selected asset.

use crate::app_state::AppState;
use gpui_kit::{
    App, Context, EventEmitter, FocusHandle, Focusable, IntoElement, Render, Window,
    component::{
        ActiveTheme, Icon,
        button::Button,
        dock::{BasePanel, Panel, PanelEvent},
    },
    div,
    prelude::*,
};
use pg_model::KindId;

fn stable_id(text: &str) -> u64 {
    text.bytes().fold(1469598103934665603u64, |hash, byte| {
        (hash ^ byte as u64).wrapping_mul(1099511628211)
    })
}

pub struct ResourcesPanel {
    focus_handle: FocusHandle,
    state: gpui_kit::Entity<AppState>,
    selected: Option<String>,
}

impl ResourcesPanel {
    pub(crate) fn set_state(&mut self, state: gpui_kit::Entity<AppState>, cx: &mut Context<Self>) {
        if self.state.entity_id() == state.entity_id() {
            return;
        }
        self.state = state;
        cx.notify();
    }

    pub fn new(state: gpui_kit::Entity<AppState>, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            state,
            selected: None,
        }
    }

    fn entries(&self, cx: &App) -> Vec<(String, String)> {
        let state = self.state.read(cx);
        state
            .document
            .assets()
            .hashes()
            .into_iter()
            .map(|hash| {
                let kind = state
                    .document
                    .assets()
                    .mime_of(&hash)
                    .map(pg_storage::AssetKind::from_mime)
                    .unwrap_or(pg_storage::AssetKind::Other);
                let label = match kind {
                    pg_storage::AssetKind::Video => crate::i18n::ui().video,
                    pg_storage::AssetKind::Audio => crate::i18n::ui().audio,
                    pg_storage::AssetKind::Image => crate::i18n::ui().image,
                    pg_storage::AssetKind::Other => crate::i18n::ui().node,
                };
                (hash, label.to_string())
            })
            .collect()
    }

    fn place_media(&mut self, kind: u128, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hash) = self.selected.clone() else {
            return;
        };
        let p = window.mouse_position();
        let center = self
            .state
            .read(cx)
            .screen_to_world(p.x.as_f32(), p.y.as_f32());
        self.state.update(cx, |s, cx| {
            let mime = s
                .document
                .assets()
                .mime_of(&hash)
                .unwrap_or("application/octet-stream")
                .to_owned();
            let id = s.create_media_node(KindId::from_u128(kind), &hash, &mime, center, None);
            s.selection.select(id);
            cx.notify();
        });
    }
}

impl BasePanel for ResourcesPanel {
    fn panel_name(&self) -> &'static str {
        "resources"
    }
}

impl Panel for ResourcesPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Icon::new(gpui_kit::assets::IconName::FolderOpen)
    }
}

impl EventEmitter<PanelEvent> for ResourcesPanel {}

impl Focusable for ResourcesPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ResourcesPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entries = self.entries(cx);
        let muted = cx.theme().muted_foreground;
        let selected = self.selected.clone();
        div()
            .id("resources-panel")
            .size_full()
            .overflow_scroll()
            .p_2()
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .child(crate::i18n::ui().resources),
            )
            .when(entries.is_empty(), |this| {
                this.child(
                    div()
                        .mt_2()
                        .text_color(muted)
                        .child(crate::i18n::ui().no_resources),
                )
            })
            .children(entries.into_iter().map(|(hash, label)| {
                let id = hash.clone();
                let is_selected = selected.as_deref() == Some(hash.as_str());
                div()
                    .id(("resource", stable_id(&hash)))
                    .mt_1()
                    .p_1()
                    .rounded_md()
                    .bg(if is_selected {
                        cx.theme().colors.accent.alpha(0.18)
                    } else {
                        cx.theme().colors.muted.alpha(0.08)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some(id.clone());
                        cx.notify();
                    }))
                    .child(div().text_xs().child(label))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(hash.chars().take(12).collect::<String>()),
                    )
            }))
            .when(selected.is_some(), |this| {
                this.mt_3()
                    .child(
                        Button::new("resource-create-video")
                            .label(crate::i18n::ui().create_video)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.place_media(crate::node_registry::MEDIA_VIDEO, window, cx);
                            })),
                    )
                    .child(
                        Button::new("resource-create-audio")
                            .mt_1()
                            .label(crate::i18n::ui().create_audio)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.place_media(crate::node_registry::MEDIA_AUDIO, window, cx);
                            })),
                    )
            })
    }
}

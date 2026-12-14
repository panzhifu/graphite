//! Console panel: the application's recent log stream.

use crate::app_state::AppState;
use gpui_kit::{
    App, Context, EventEmitter, FocusHandle, Focusable, IntoElement, Render, Window,
    component::{
        ActiveTheme, Icon,
        dock::{BasePanel, Panel, PanelEvent},
    },
    div,
    prelude::*,
};

const MAX_LINES: usize = 200;

pub struct ConsolePanel {
    focus_handle: FocusHandle,
}

impl ConsolePanel {
    pub fn new(_state: gpui_kit::Entity<AppState>, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
        }
    }
}

impl BasePanel for ConsolePanel {
    fn panel_name(&self) -> &'static str {
        "console"
    }
}

impl Panel for ConsolePanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Icon::new(gpui_kit::assets::IconName::SquareTerminal)
    }
}

impl EventEmitter<PanelEvent> for ConsolePanel {}

impl Focusable for ConsolePanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ConsolePanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let lines: Vec<String> = pg_log::handle()
            .map(|handle| {
                let entries = handle.entries_since(0, None, None);
                let start = entries.len().saturating_sub(MAX_LINES);
                entries
                    .into_iter()
                    .skip(start)
                    .map(|entry| {
                        format!(
                            "{} [{}] {}: {}",
                            entry.timestamp, entry.level, entry.target, entry.message
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();

        div()
            .id("console")
            .size_full()
            .overflow_scroll()
            .p_2()
            .font_family("monospace")
            .text_xs()
            .when(lines.is_empty(), |this| {
                this.child(div().text_color(muted).child(crate::i18n::ui().no_logs))
            })
            .children(lines.into_iter().map(|line| div().child(line)))
    }
}

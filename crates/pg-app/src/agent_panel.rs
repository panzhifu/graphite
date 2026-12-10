use gpui_kit::component::button::Button;
use gpui_kit::component::input::Textarea;
use gpui_kit::component::{ActiveTheme, Sizable};
use gpui_kit::*;
use pg_i18n::Language;

use crate::app_state::AppState;

fn label(language: Language, zh: &'static str, en: &'static str) -> &'static str {
    match language {
        Language::ZhCn => zh,
        Language::EnUs => en,
    }
}

pub(crate) fn render_agent_panel(state: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let theme = cx.theme();
    let background = theme.background;
    let border = theme.border;
    let foreground = theme.foreground;
    let muted = theme.muted_foreground;
    let accent = theme.accent;

    let mut output = div()
        .id("agent-output")
        .flex_1()
        .min_h(px(0.0))
        .overflow_hidden()
        .flex()
        .flex_col()
        .gap_1()
        .px(px(12.0))
        .py(px(10.0));

    if state.agent_output.trim().is_empty() {
        output = output.child(div().text_color(muted).child(label(
            state.config.language,
            "输入提示词，按 Ctrl+Enter 或点击运行。",
            "Type a prompt, then press Ctrl+Enter or click Run.",
        )));
    } else {
        for line in state.agent_output.lines() {
            output = output.child(div().text_color(foreground).child(line.to_string()));
        }
    }

    let run_label = if state.agent_running {
        label(state.config.language, "运行中…", "Running…")
    } else {
        label(state.config.language, "运行", "Run")
    };
    let clear_label = label(state.config.language, "清空", "Clear");
    let title = label(state.config.language, "Agent", "Agent");
    let prompt_placeholder = label(
        state.config.language,
        "给 DeepSeek 的提示词…",
        "Prompt for DeepSeek…",
    );

    gpui_base::v_flex()
        .id("agent-panel")
        .w(px(360.0))
        .h_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .bg(background)
        .border_1()
        .border_color(border)
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .px(px(12.0))
                .py(px(10.0))
                .child(div().text_color(foreground).child(title))
                .child(div().text_color(accent).child(state.agent_status.clone()))
                .child(div().text_color(muted).child(prompt_placeholder)),
        )
        .child(output)
        .child(
            div()
                .px(px(8.0))
                .py(px(8.0))
                .border_1()
                .border_color(border)
                .child(
                    Textarea::new(&state.agent_prompt)
                        .appearance(false)
                        .bordered(false)
                        .w_full()
                        .h(px(84.0)),
                ),
        )
        .child(
            gpui_base::h_flex()
                .flex_shrink_0()
                .items_center()
                .gap_2()
                .px(px(8.0))
                .py(px(8.0))
                .child(
                    Button::new("agent-run")
                        .label(run_label)
                        .small()
                        .on_click(cx.listener(AppState::run_agent_click)),
                )
                .child(
                    Button::new("agent-clear")
                        .label(clear_label)
                        .small()
                        .on_click(cx.listener(AppState::clear_agent_click)),
                ),
        )
        .into_any_element()
}

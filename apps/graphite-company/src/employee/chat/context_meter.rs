//! Composer context-occupancy status strip and click-open breakdown panel.
//!
//! Follows DeepSeek Harness's meter: provider usage anchors the numerator,
//! surface deltas after the sampled request are estimated, and the model
//! window is read from the configured model's provider metadata.

use super::super::EmployeeView;
use gpui_kit::{
    AnyElement, Context, Hsla, IntoElement, ParentElement, Styled,
    component::{
        ActiveTheme, Sizable as _, Theme,
        button::{Button, ButtonVariants as _},
        h_flex,
        progress::ProgressCircle,
        v_flex,
    },
    div,
    prelude::*,
    px, relative,
};
use pg_agent_core::{ContextBudget, ContextSnapshot};

fn scaled(value: f64) -> String {
    if value >= 100. {
        format!("{value:.0}")
    } else {
        let rounded = (value * 10.).round() / 10.;
        if (rounded - rounded.trunc()).abs() < 0.05 {
            format!("{rounded:.0}")
        } else {
            format!("{rounded:.1}")
        }
    }
}

fn format_tokens(value: usize) -> String {
    if value < 1_000 {
        value.to_string()
    } else if value < 1_000_000 {
        format!("{}K", scaled(value as f64 / 1_000.))
    } else {
        format!("{}M", scaled(value as f64 / 1_000_000.))
    }
}

fn meter_color(percent: u32, theme: &Theme) -> Hsla {
    if percent >= 95 {
        theme.danger
    } else if percent >= 80 {
        theme.warning
    } else {
        theme.muted_foreground
    }
}

fn meter_row(label: &str, value: String, swatch: Option<Hsla>, theme: &Theme) -> impl IntoElement {
    let mut row = h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap_3()
        .text_size(px(11.));
    if let Some(color) = swatch {
        row = row.child(
            h_flex()
                .items_center()
                .gap(px(6.))
                .child(div().size(px(8.)).rounded(px(2.)).bg(color))
                .child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(label.to_owned()),
                ),
        );
    } else {
        row = row.child(
            div()
                .text_color(theme.muted_foreground)
                .child(label.to_owned()),
        );
    }
    row.child(
        div()
            .min_w_0()
            .truncate()
            .text_color(theme.foreground)
            .child(value),
    )
}

impl EmployeeView {
    pub(super) fn context_meter_snapshot(&self) -> Option<ContextSnapshot> {
        let budget = ContextBudget::new(
            self.config.ai.context_max_events,
            self.config.ai.context_max_chars,
            self.config.ai.context_keep_recent,
        );
        pg_agent_core::context_snapshot(&self.chat.session, budget)
    }

    pub(super) fn context_meter_status(
        &self,
        snapshot: &ContextSnapshot,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let percent = snapshot.percent();
        let color = meter_color(percent, theme);
        h_flex()
            .w_full()
            .items_center()
            .child(
                Button::new("chat-context-meter")
                    .ghost()
                    .xsmall()
                    .tooltip(format!("上下文已用 {percent}%"))
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.chat.context_open = !view.chat.context_open;
                        cx.notify();
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(5.))
                            .child(
                                ProgressCircle::new("chat-context-ring")
                                    .value(percent as f32)
                                    .color(color)
                                    .with_size(px(20.)),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(color)
                                    .child(format!("{percent}%")),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn context_meter_panel(
        &self,
        snapshot: &ContextSnapshot,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let percent = snapshot.percent();
        let color = meter_color(percent, theme);
        let total = snapshot
            .system_tokens
            .saturating_add(snapshot.tools_tokens)
            .saturating_add(snapshot.message_tokens);
        let filled = percent as f32 / 100.;

        let mut bar = div()
            .w_full()
            .h(px(4.))
            .rounded(px(2.))
            .bg(theme.muted.alpha(0.5))
            .flex()
            .overflow_hidden();
        if total == 0 {
            if filled > 0. {
                bar = bar.child(div().h_full().flex_none().w(relative(filled)).bg(color));
            }
        } else {
            for (tokens, tint) in [
                (snapshot.system_tokens, theme.primary),
                (snapshot.tools_tokens, theme.warning),
                (snapshot.message_tokens, theme.success),
            ] {
                let width = filled * tokens as f32 / total as f32;
                if width > 0. {
                    bar = bar.child(div().h_full().flex_none().w(relative(width)).bg(tint));
                }
            }
        }

        let rows = [
            ("系统提示词", snapshot.system_tokens, theme.primary),
            ("工具定义", snapshot.tools_tokens, theme.warning),
            ("对话消息", snapshot.message_tokens, theme.success),
        ];
        let mut panel = v_flex()
            .id("chat-context-panel")
            .occlude()
            .w_full()
            .max_w(px(300.))
            .p_3()
            .gap_2()
            .rounded(px(12.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .shadow_lg()
            .text_color(theme.foreground)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme.muted_foreground)
                            .child("上下文已用"),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(color)
                            .child(format!("{percent}%")),
                    )
                    .child(
                        div()
                            .ml_auto()
                            .text_size(px(12.))
                            .text_color(theme.foreground)
                            .child(format!(
                                "~{} / {}",
                                format_tokens(snapshot.projected_tokens),
                                format_tokens(snapshot.context_window)
                            )),
                    ),
            )
            .child(bar);
        for (label, tokens, tint) in rows {
            panel = panel.child(meter_row(
                label,
                format!("~{}", format_tokens(tokens)),
                Some(tint),
                theme,
            ));
        }
        panel = panel
            .child(div().w_full().h(px(1.)).bg(theme.border))
            .child(meter_row(
                "本地裁剪预算",
                format!(
                    "{} / {} 字符",
                    format_tokens(snapshot.local_chars),
                    format_tokens(snapshot.local_max_chars)
                ),
                None,
                theme,
            ))
            .child(meter_row("模型", snapshot.model.clone(), None, theme));
        panel.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::format_tokens;

    #[test]
    fn formats_compact_token_counts() {
        assert_eq!(format_tokens(950), "950");
        assert_eq!(format_tokens(32_000), "32K");
        assert_eq!(format_tokens(18_200), "18.2K");
        assert_eq!(format_tokens(1_200_000), "1.2M");
    }
}

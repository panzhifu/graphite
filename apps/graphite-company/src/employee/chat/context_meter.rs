//! Composer context-occupancy status strip and click-open breakdown panel.
//!
//! Follows DeepSeek Harness's meter: provider usage anchors the numerator,
//! surface deltas after the sampled request are estimated, and the model
//! window is read from the configured model's provider metadata.

use super::super::EmployeeView;
use super::stats::{ChatStats, format_speed, format_tokens};
use gpui_kit::{
    AnyElement, Context, Hsla, IntoElement, ParentElement, Styled,
    assets::IconName,
    component::{
        ActiveTheme, Icon, Sizable as _, Theme,
        button::{Button, ButtonVariants as _},
        h_flex,
        progress::ProgressCircle,
        v_flex,
    },
    div,
    prelude::*,
    px, relative,
};
use pg_agent_core::{
    ContextBudget, ContextPolicy, ContextSnapshot, ModelProviderConfig, SessionEvent,
    context_snapshot_with_spec, resolve_context_spec,
};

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
    /// Recompute session stats and context occupancy only when the session
    /// changed, not on every frame/delta.
    pub(super) fn ensure_chat_metrics(&mut self) {
        if !self.chat.metrics_dirty {
            return;
        }
        self.chat.cached_snapshot = self.compute_context_meter_snapshot();
        self.chat.cached_stats = ChatStats::from_session(&self.chat.session);
        self.chat.metrics_dirty = false;
    }

    fn compute_context_meter_snapshot(&self) -> Option<ContextSnapshot> {
        let budget = ContextBudget::new(
            self.config.ai.context_max_events,
            self.config.ai.context_max_chars,
            self.config.ai.context_keep_recent,
        );
        let session = &self.chat.session;
        let usage_window = session
            .events()
            .filter_map(|event| match event {
                SessionEvent::Usage { context_window, .. } => Some(*context_window),
                _ => None,
            })
            .last();
        let selection = match &self.chat.target {
            Some(target) => self
                .config
                .ai
                .resolve_selection(&target.id, &target.role_ids),
            None => self.config.ai.resolve_selection("", &[]),
        };
        let model_config = ModelProviderConfig {
            provider: self.config.ai.provider.clone(),
            api: self.config.ai.api.clone(),
            api_key: None,
            base_url: self.config.ai.base_url.clone(),
            model: selection.model,
            reasoning_effort: selection.reasoning_effort,
        };
        let info = self.context_windows.peek(&model_config);
        let context_window =
            usage_window.or_else(|| info.as_ref().map(|info| info.context_window))?;
        let policy = self
            .config
            .context
            .for_model(&model_config.provider, &model_config.model);
        let spec = resolve_context_spec(
            ContextPolicy {
                auto: policy.auto,
                soft_limit_tokens: policy.soft_limit_tokens,
                threshold_percent: policy.threshold_percent,
                headroom_tokens: policy.headroom_tokens,
                reserve_tokens: policy.reserve_tokens,
                keep_recent_tokens: policy.keep_recent_tokens,
            },
            context_window,
            info.as_ref().and_then(|info| info.max_output_tokens),
        );
        context_snapshot_with_spec(session, budget, Some(&spec))
    }

    pub(super) fn context_meter_snapshot(&mut self) -> Option<ContextSnapshot> {
        self.ensure_chat_metrics();
        self.chat.cached_snapshot.clone()
    }

    /// Composer-dock style readings placed at the bottom of the left chat
    /// panel: activity (turns/steps/speed), token usage (total/cache hit) and
    /// the context-occupancy ring.
    pub(super) fn chat_status_dock(
        &mut self,
        snapshot: Option<&ContextSnapshot>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.ensure_chat_metrics();
        let theme = cx.theme();
        let stats = &self.chat.cached_stats;
        let show_activity = stats.steps > 0;
        let show_usage = stats.total_tokens() > 0;
        if !show_activity && !show_usage && snapshot.is_none() {
            return None;
        }
        let mut row = h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap_x(px(2.))
            .gap_y(px(2.))
            .px(px(6.))
            .py(px(3.));
        if show_activity {
            let mut label = format!("{} 轮 {} 步", stats.turns, stats.steps);
            if let Some(speed) = stats.tokens_per_second() {
                label.push_str(" · ");
                label.push_str(&format_speed(speed));
            }
            row = row.child(
                Button::new("chat-stat-activity")
                    .ghost()
                    .xsmall()
                    .tooltip(label.clone())
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                Icon::new(IconName::Gauge)
                                    .size(px(13.))
                                    .text_color(theme.muted_foreground),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme.muted_foreground)
                                    .child(label),
                            ),
                    ),
            );
        }
        if show_usage {
            let mut label = format!("累计 {} tok", format_tokens(stats.total_tokens()));
            if let Some(percent) = stats.cache_hit_percent() {
                label.push_str(&format!(" · 缓存命中 {percent}%"));
            }
            let usage_tooltip =
                format!("{label}（会话累计请求 token；系统提示与工具定义每步重复计入）");
            row = row.child(
                Button::new("chat-stat-usage")
                    .ghost()
                    .xsmall()
                    .tooltip(usage_tooltip)
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                Icon::new(IconName::Database)
                                    .size(px(13.))
                                    .text_color(theme.muted_foreground),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme.muted_foreground)
                                    .child(label),
                            ),
                    ),
            );
        }
        if let Some(snapshot) = snapshot {
            let percent = snapshot.percent();
            let color = meter_color(percent, theme);
            row = row.child(
                Button::new("chat-context-meter")
                    .ghost()
                    .xsmall()
                    .tooltip(format!(
                        "有效上下文已用 {percent}%（阈值 {} tokens，模型窗口 {}%）",
                        snapshot.threshold_tokens,
                        snapshot.provider_percent()
                    ))
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.chat.context_open = !view.chat.context_open;
                        cx.notify();
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                ProgressCircle::new("chat-context-ring")
                                    .value(percent as f32)
                                    .color(color)
                                    .with_size(px(16.)),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(color)
                                    .child(format!("{percent}%")),
                            ),
                    ),
            );
        }
        Some(row.into_any_element())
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
            .saturating_add(snapshot.message_tokens)
            .saturating_add(snapshot.other_tokens);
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
                (snapshot.other_tokens, theme.muted_foreground),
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
            ("模板/其他", snapshot.other_tokens, theme.muted_foreground),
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
                            .child("有效上下文已用"),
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
                                format_tokens(snapshot.threshold_tokens)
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
                "有效窗口",
                format!(
                    "{} / {} ({}%)",
                    format_tokens(snapshot.effective_window),
                    format_tokens(snapshot.context_window),
                    snapshot.provider_percent()
                ),
                None,
                theme,
            ))
            .child(meter_row(
                "压缩阈值 / 保留",
                format!(
                    "{} / {} tokens",
                    format_tokens(snapshot.threshold_tokens),
                    format_tokens(snapshot.retain_tokens)
                ),
                None,
                theme,
            ))
            .child(meter_row(
                "模型窗口占比",
                format!(
                    "~{} / {} ({}%)",
                    format_tokens(snapshot.projected_tokens),
                    format_tokens(snapshot.context_window),
                    snapshot.provider_percent()
                ),
                None,
                theme,
            ))
            .child(meter_row(
                "上下文投影字符",
                format!(
                    "{} / {} 字符 ({}%)",
                    format_tokens(snapshot.local_chars),
                    format_tokens(snapshot.local_max_chars),
                    snapshot.local_percent()
                ),
                None,
                theme,
            ))
            .child(meter_row("模型", snapshot.model.clone(), None, theme));
        panel.into_any_element()
    }
}

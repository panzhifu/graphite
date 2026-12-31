//! Task page dialogs: lane settings, task creation, drag confirmation and reason prompts.

use super::{
    TaskPanel, TaskView,
    actions::{TaskAction, TaskFilter},
    board::lane_color,
    drop::{ConfirmPrompt, DropPlan, ReasonKind, ReasonPrompt, plan_drop},
    prefs,
};
use crate::company_workbench::model::TaskId;
use gpui_kit::{
    AnyElement, Context, ElementId, Focusable as _, FontWeight, IntoElement, ParentElement,
    SharedString, Styled, TestSupportExt, Window,
    component::{Theme, h_flex, input::Input, v_flex},
    div,
    prelude::*,
    px,
};

impl TaskPanel {
    pub(super) fn set_view(&mut self, view: TaskView, cx: &mut Context<Self>) {
        self.view = view;
        if view == TaskView::Board {
            self.filter = TaskFilter::All;
        }
        self.list_scroll.set_offset(Default::default());
        self.board_scroll.set_offset(Default::default());
        self.persist_preferences();
        cx.notify();
    }

    pub(super) fn set_embedded_view(&mut self, view: TaskView, cx: &mut Context<Self>) {
        self.view = view;
        if view == TaskView::Board {
            self.filter = TaskFilter::All;
        }
        self.drag_over = None;
        self.list_scroll.set_offset(Default::default());
        self.board_scroll.set_offset(Default::default());
        prefs::save_embedded_view(view);
        cx.notify();
    }

    pub(super) fn persist_preferences(&self) {
        prefs::save_board_preferences(self.view, &self.lane_order, &self.hidden_lanes);
    }

    pub(super) fn move_lane(&mut self, lane: TaskFilter, offset: isize, cx: &mut Context<Self>) {
        let Some(index) = self.lane_order.iter().position(|item| *item == lane) else {
            return;
        };
        let Some(target) = index.checked_add_signed(offset) else {
            return;
        };
        if target >= self.lane_order.len() {
            return;
        }
        self.lane_order.swap(index, target);
        self.persist_preferences();
        cx.notify();
    }

    pub(super) fn toggle_lane_hidden(&mut self, lane: TaskFilter, cx: &mut Context<Self>) {
        if let Some(index) = self.hidden_lanes.iter().position(|item| *item == lane) {
            self.hidden_lanes.remove(index);
        } else {
            self.hidden_lanes.push(lane);
        }
        self.persist_preferences();
        cx.notify();
    }

    pub(super) fn reset_lanes(&mut self, cx: &mut Context<Self>) {
        self.lane_order = TaskFilter::LANES.to_vec();
        self.hidden_lanes.clear();
        self.persist_preferences();
        cx.notify();
    }

    pub(super) fn request_drop(
        &mut self,
        task_id: TaskId,
        target: TaskFilter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((plan, title)) = self
            .task(task_id)
            .map(|task| (plan_drop(task, target), task.title().to_owned()))
        else {
            return;
        };
        match plan {
            DropPlan::Noop => {}
            DropPlan::Action(action) => {
                self.run_action(action, cx);
            }
            DropPlan::Confirm { message, action } => {
                self.notice = None;
                self.confirm_prompt = Some(ConfirmPrompt {
                    title,
                    message,
                    action,
                });
                cx.notify();
            }
            DropPlan::Reason(kind) => {
                self.comment
                    .update(cx, |input, cx| input.set_value("", window, cx));
                self.comment.focus_handle(cx).focus(window, cx);
                self.notice = None;
                self.reason_prompt = Some(ReasonPrompt {
                    task_id,
                    title,
                    kind,
                });
                cx.notify();
            }
            DropPlan::Invalid(message) => {
                self.notice = Some(Err(message));
                cx.notify();
            }
        }
    }

    pub(super) fn accept_confirm_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.confirm_prompt.take() else {
            return;
        };
        self.run_action(prompt.action, cx);
    }

    pub(super) fn cancel_confirm_prompt(&mut self, cx: &mut Context<Self>) {
        self.confirm_prompt = None;
        cx.notify();
    }

    pub(super) fn accept_reason_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.reason_prompt.clone() else {
            return;
        };
        let reason = self.comment_text(cx);
        if reason.is_empty() {
            self.notice = Some(Err(prompt.kind.empty_error().into()));
            cx.notify();
            return;
        }
        self.reason_prompt = None;
        let action = match prompt.kind {
            ReasonKind::Block => TaskAction::Block(prompt.task_id, reason),
            ReasonKind::Cancel => TaskAction::Cancel(prompt.task_id, reason),
        };
        self.run_action(action, cx);
    }

    pub(super) fn cancel_reason_prompt(&mut self, cx: &mut Context<Self>) {
        self.reason_prompt = None;
        self.notice = None;
        cx.notify();
    }

    pub(super) fn page_overlay(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.reason_prompt.is_some() {
            return Some(self.reason_dialog_overlay(theme, cx));
        }
        if self.confirm_prompt.is_some() {
            return Some(self.confirm_dialog_overlay(theme, cx));
        }
        if self.create_dialog.is_some() {
            return Some(self.create_dialog_overlay(theme, cx));
        }
        if self.lanes_open {
            return Some(self.lanes_dialog_overlay(theme, cx));
        }
        None
    }

    pub(super) fn mini_button(
        &self,
        id: String,
        label: impl Into<SharedString>,
        theme: &Theme,
        cx: &Context<Self>,
        click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        div()
            .id(ElementId::Name(id.into()))
            .flex()
            .items_center()
            .justify_center()
            .h(px(24.))
            .px(px(8.))
            .rounded(px(6.))
            .text_size(px(11.))
            .text_color(theme.muted_foreground)
            .cursor_pointer()
            .hover(move |style| style.bg(theme.muted).text_color(theme.foreground))
            .child(label.into())
            .on_click(cx.listener(move |panel, _, _, cx| click(panel, cx)))
            .test_support()
            .into_any_element()
    }

    fn lanes_dialog_overlay(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let counts = |lane: TaskFilter| match &self.snapshot {
            Some(Ok(snapshot)) => snapshot
                .tasks
                .iter()
                .filter(|task| lane.matches(task.status()))
                .count(),
            _ => 0,
        };
        let total = self.lane_order.len();
        let mut rows = v_flex().w_full().gap(px(6.));
        for (index, lane) in self.lane_order.iter().copied().enumerate() {
            let hidden = self.hidden_lanes.contains(&lane);
            let count = counts(lane);
            let mut row = h_flex()
                .w_full()
                .gap(px(8.))
                .items_center()
                .px(px(10.))
                .py(px(7.))
                .rounded(px(8.))
                .bg(theme.muted.alpha(0.22))
                .child(
                    div()
                        .size(px(9.))
                        .rounded(px(99.))
                        .bg(lane_color(lane, theme)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.))
                        .text_color(if hidden {
                            theme.muted_foreground
                        } else {
                            theme.foreground
                        })
                        .child(lane.label()),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme.muted_foreground)
                        .child(format!("{count}")),
                );
            if index > 0 {
                row = row.child(self.mini_button(
                    format!("task-lane-up-{}", lane.key()),
                    "上移",
                    theme,
                    cx,
                    move |panel, cx| panel.move_lane(lane, -1, cx),
                ));
            }
            if index + 1 < total {
                row = row.child(self.mini_button(
                    format!("task-lane-down-{}", lane.key()),
                    "下移",
                    theme,
                    cx,
                    move |panel, cx| panel.move_lane(lane, 1, cx),
                ));
            }
            row = row.child(self.mini_button(
                format!("task-lane-toggle-{}", lane.key()),
                if hidden { "显示" } else { "隐藏" },
                theme,
                cx,
                move |panel, cx| panel.toggle_lane_hidden(lane, cx),
            ));
            rows = rows.child(row);
        }
        let note = match &self.notice {
            Some(Err(message)) => Some(message.clone()),
            _ => None,
        };
        self.modal_frame(
            theme,
            "泳道设置",
            "调整看板泳道的显示顺序与显隐；已取消泳道仅在存在任务时显示。",
            v_flex()
                .w_full()
                .gap(px(12.))
                .child(rows)
                .when_some(note, |card, message| {
                    card.child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.danger)
                            .child(message),
                    )
                })
                .child(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap(px(8.))
                        .child(self.action_button(
                            "task-lanes-reset",
                            "恢复默认",
                            false,
                            cx,
                            |panel, cx| panel.reset_lanes(cx),
                        ))
                        .child(self.action_button(
                            "task-lanes-close",
                            "完成",
                            true,
                            cx,
                            |panel, cx| {
                                panel.lanes_open = false;
                                cx.notify();
                            },
                        )),
                )
                .into_any_element(),
        )
    }

    fn confirm_dialog_overlay(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(prompt) = &self.confirm_prompt else {
            return div().into_any_element();
        };
        self.modal_frame(
            theme,
            "确认状态流转",
            &format!("任务 · {}", prompt.title),
            v_flex()
                .w_full()
                .gap(px(12.))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme.foreground)
                        .child(prompt.message.clone()),
                )
                .child(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap(px(8.))
                        .child(self.action_button(
                            "task-confirm-cancel",
                            "取消",
                            false,
                            cx,
                            |panel, cx| panel.cancel_confirm_prompt(cx),
                        ))
                        .child(self.action_button(
                            "task-confirm-accept",
                            "确认",
                            true,
                            cx,
                            |panel, cx| panel.accept_confirm_prompt(cx),
                        )),
                )
                .into_any_element(),
        )
    }

    fn reason_dialog_overlay(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(prompt) = &self.reason_prompt else {
            return div().into_any_element();
        };
        let error = match &self.notice {
            Some(Err(message)) => Some(message.clone()),
            _ => None,
        };
        self.modal_frame(
            theme,
            prompt.kind.title(),
            &format!("任务 · {} · {}", prompt.title, prompt.kind.placeholder()),
            v_flex()
                .w_full()
                .gap(px(10.))
                .child(Input::new(&self.comment))
                .when_some(error, |card, message| {
                    card.child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.danger)
                            .child(message),
                    )
                })
                .child(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap(px(8.))
                        .child(self.action_button(
                            "task-reason-cancel",
                            "取消",
                            false,
                            cx,
                            |panel, cx| panel.cancel_reason_prompt(cx),
                        ))
                        .child(self.action_button(
                            "task-reason-accept",
                            "确认",
                            true,
                            cx,
                            |panel, cx| panel.accept_reason_prompt(cx),
                        )),
                )
                .into_any_element(),
        )
    }

    pub(super) fn modal_frame(
        &self,
        theme: &Theme,
        title: &str,
        subtitle: &str,
        body: AnyElement,
    ) -> AnyElement {
        v_flex()
            .absolute()
            .inset_0()
            .occlude()
            .items_center()
            .justify_center()
            .px(px(16.))
            .py(px(16.))
            .bg(gpui_kit::black().alpha(0.4))
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(520.))
                    .gap(px(12.))
                    .p(px(18.))
                    .rounded(px(14.))
                    .bg(theme.background)
                    .border_1()
                    .border_color(theme.border)
                    .shadow_lg()
                    .text_size(px(12.))
                    .text_color(theme.foreground)
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title.to_owned()),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child(subtitle.to_owned()),
                    )
                    .child(body),
            )
            .into_any_element()
    }
}

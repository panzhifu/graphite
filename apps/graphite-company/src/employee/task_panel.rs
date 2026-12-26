//! Task list panel for the company workbench side bar.

use crate::company_workbench::{
    ledger::TaskLedger, model::TaskStatus, sqlite_task_repository::SqliteTaskRepository,
    task::Task, workspace_store::CompanyWorkspace,
};
use gpui_kit::{
    Context, ElementId, EventEmitter, FocusHandle, FontWeight, IntoElement, Render, ScrollHandle,
    TestSupportExt, Window,
    assets::IconName,
    component::{ActiveTheme, Icon, h_flex, v_flex},
    div,
    prelude::*,
    px,
};
use pg_canvas_ui::scroll::floating_scrollbar;

pub(super) enum TaskPanelEvent {
    Close,
}

pub(super) struct TaskPanel {
    tasks: Option<Result<Vec<Task>, String>>,
    loading: bool,
    focus: FocusHandle,
    scroll: ScrollHandle,
}

impl EventEmitter<TaskPanelEvent> for TaskPanel {}

impl TaskPanel {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut panel = Self {
            tasks: None,
            loading: false,
            focus,
            scroll: ScrollHandle::new(),
        };
        panel.reload(cx);
        panel
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { load_tasks() })
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.loading = false;
                panel.tasks = Some(result);
                cx.notify();
            });
        })
        .detach();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(TaskPanelEvent::Close);
    }

    fn button(
        &self,
        id: &'static str,
        label: impl Into<gpui_kit::SharedString>,
        cx: &Context<Self>,
        click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .h(px(29.))
            .px(px(10.))
            .rounded(px(7.))
            .text_size(px(12.))
            .cursor_pointer()
            .text_color(cx.theme().muted_foreground)
            .hover(|style| style.bg(cx.theme().muted))
            .child(label.into())
            .on_click(cx.listener(move |this, _, _, cx| click(this, cx)))
            .test_support()
    }
}

fn load_tasks() -> Result<Vec<Task>, String> {
    let workspace = CompanyWorkspace::new(pg_config::FileConfigStore::default_directory());
    let path = workspace
        .database_path()
        .map_err(|error| error.to_string())?;
    if !path.exists() {
        return Ok(Vec::new());
    }
    let repository = SqliteTaskRepository::open(&path).map_err(|error| error.to_string())?;
    TaskLedger::new(repository)
        .list()
        .map_err(|error| error.to_string())
}

fn status_label(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Proposed => "已提出",
        TaskStatus::Ready => "待开始",
        TaskStatus::InProgress => "进行中",
        TaskStatus::AwaitingDocumentReview => "待审阅",
        TaskStatus::Completed => "已完成",
        TaskStatus::Blocked => "阻塞",
        TaskStatus::Cancelled => "已取消",
    }
}

impl Render for TaskPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let header = h_flex()
            .w_full()
            .h(px(64.))
            .flex_shrink_0()
            .px(px(22.))
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .child(Icon::new(IconName::ListTree).size(px(18.)))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("任务"),
            )
            .child(div().flex_1())
            .child(self.button("task-refresh", "刷新", cx, |panel, cx| panel.reload(cx)))
            .child(self.button("task-close", "关闭", cx, |panel, cx| panel.close(cx)));
        let body = match &self.tasks {
            None => div()
                .p(px(22.))
                .text_size(px(12.))
                .text_color(theme.muted_foreground)
                .child("正在读取任务…")
                .into_any_element(),
            Some(Err(error)) => div()
                .p(px(22.))
                .text_size(px(12.))
                .text_color(theme.danger)
                .child(format!("读取任务失败 · {error}"))
                .into_any_element(),
            Some(Ok(tasks)) if tasks.is_empty() => div()
                .p(px(22.))
                .text_size(px(12.))
                .text_color(theme.muted_foreground)
                .child("暂无任务。可以在总智能体对话中通过 company.task 工具创建和分派任务，然后点击刷新。")
                .into_any_element(),
            Some(Ok(tasks)) => {
                let mut list = v_flex().w_full().gap_2().p(px(18.));
                for task in tasks {
                    let status = task.status();
                    let (label, color) = match status {
                        TaskStatus::Completed => (status_label(status), theme.success),
                        TaskStatus::Blocked => (status_label(status), theme.danger),
                        TaskStatus::InProgress | TaskStatus::AwaitingDocumentReview => {
                            (status_label(status), theme.primary)
                        }
                        _ => (status_label(status), theme.muted_foreground),
                    };
                    let assignee = task
                        .assignee_id()
                        .map_or_else(|| "未分派".to_owned(), ToString::to_string);
                    let mut card = v_flex()
                        .w_full()
                        .gap_1()
                        .p_2()
                        .rounded(px(9.))
                        .bg(theme.muted.alpha(0.35))
                        .border_1()
                        .border_color(theme.border)
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(task.title().to_owned()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(color)
                                        .child(label),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme.muted_foreground)
                                .child(format!(
                                    "{} · 负责人 {} · 文档 {} 项",
                                    task.id(),
                                    assignee,
                                    task.document_references().len()
                                )),
                        );
                    if let Some(reason) = task.blocked_reason() {
                        card = card.child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme.danger)
                                .child(reason.to_owned()),
                        );
                    }
                    list = list.child(card);
                }
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        div()
                            .id("company-task-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(list),
                    )
                    .child(floating_scrollbar(&self.scroll, cx))
                    .into_any_element()
            }
        };
        v_flex()
            .id(ElementId::Name("company-task-panel".into()))
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &gpui_kit::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close(cx);
                }
            }))
            .rounded(px(16.))
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .bg(theme.background)
            .text_color(theme.foreground)
            .text_size(px(13.))
            .line_height(px(20.))
            .child(header)
            .child(body)
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_status_labels_are_stable() {
        assert_eq!(status_label(TaskStatus::AwaitingDocumentReview), "待审阅");
        assert_eq!(status_label(TaskStatus::Completed), "已完成");
    }
}

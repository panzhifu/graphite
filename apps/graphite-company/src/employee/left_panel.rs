//! Selected-agent left column: conversation and task tabs.

use super::EmployeeView;
use super::task_panel::{TaskPanel, TaskPanelEvent};
use gpui_kit::{
    AnyElement, Context, ElementId, FontWeight, IntoElement, ParentElement, Styled, Window,
    component::{ActiveTheme, h_flex, v_flex},
    div,
    prelude::*,
    px,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LeftTab {
    Chat,
    Tasks,
}

#[cfg(feature = "agent")]
impl EmployeeView {
    pub(super) fn set_left_tab(
        &mut self,
        tab: LeftTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if tab == LeftTab::Tasks && self.agent_task_panel.is_none() {
            let employee = self.selected_employee_id();
            let panel = cx.new(|cx| TaskPanel::new_for_employee(employee, window, cx));
            cx.subscribe_in(
                &panel,
                window,
                |view, source, event: &TaskPanelEvent, _window, cx| {
                    if view.agent_task_panel.as_ref() != Some(source) {
                        return;
                    }
                    if matches!(event, TaskPanelEvent::Close) {
                        view.left_tab = LeftTab::Chat;
                        view.agent_task_panel = None;
                        cx.notify();
                    }
                },
            )
            .detach();
            self.agent_task_panel = Some(panel);
        }
        self.left_tab = tab;
        if tab == LeftTab::Tasks {
            self.sync_agent_tasks_for_selected(cx);
        }
        cx.notify();
    }

    pub(super) fn sync_agent_tasks_for_selected(&mut self, cx: &mut Context<Self>) {
        if self.left_tab != LeftTab::Tasks {
            return;
        }
        let employee = self.selected_employee_id();
        if let Some(panel) = self.agent_task_panel.clone() {
            panel.update(cx, |panel, cx| panel.set_employee_filter(employee, cx));
        }
    }

    fn left_tab_button(
        &self,
        tab: LeftTab,
        label: &'static str,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let active = self.left_tab == tab;
        div()
            .id(ElementId::Name(format!("employee-left-tab-{label}").into()))
            .flex()
            .items_center()
            .justify_center()
            .h(px(26.))
            .px(px(10.))
            .rounded(px(7.))
            .text_size(px(11.))
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .cursor_pointer()
            .when(active, |item| {
                item.bg(theme.primary.alpha(0.14)).text_color(theme.primary)
            })
            .when(!active, |item| {
                item.text_color(theme.muted_foreground)
                    .hover(move |style| style.bg(theme.muted))
            })
            .child(label)
            .on_click(cx.listener(move |view, _, window, cx| {
                view.set_left_tab(tab, window, cx);
            }))
    }

    pub(super) fn left_column(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.left_tab == LeftTab::Tasks && self.agent_task_panel.is_none() {
            self.set_left_tab(LeftTab::Tasks, window, cx);
        }
        let theme = cx.theme().clone();
        let chat = self.chat_panel(window, cx);
        let tabs = h_flex()
            .flex_shrink_0()
            .w_full()
            .items_center()
            .gap_1()
            .px(px(2.))
            .child(self.left_tab_button(LeftTab::Chat, "对话", cx))
            .child(self.left_tab_button(LeftTab::Tasks, "任务", cx));
        let body = match self.left_tab {
            LeftTab::Chat => chat.unwrap_or_else(|| {
                div()
                    .p_4()
                    .text_size(px(12.))
                    .text_color(theme.muted_foreground)
                    .child("从场景中选择一个员工开始对话")
                    .into_any_element()
            }),
            LeftTab::Tasks => self
                .agent_task_panel
                .clone()
                .map(|panel| div().size_full().child(panel).into_any_element())
                .unwrap_or_else(|| {
                    div()
                        .p_4()
                        .text_size(px(12.))
                        .text_color(theme.muted_foreground)
                        .child("选择员工后查看其任务")
                        .into_any_element()
                }),
        };
        v_flex()
            .size_full()
            .gap_1()
            .child(tabs)
            .child(div().flex_1().min_h_0().w_full().child(body))
            .into_any_element()
    }
}

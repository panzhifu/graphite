//! Programmatic task selection for notifications and the selected-agent panel.

use super::super::EmployeeView;
#[cfg(feature = "agent")]
use super::actions::AssigneeFilter;
use super::{TaskPanel, TaskPanelEvent};
use crate::company_workbench::model::TaskId;
use gpui_kit::{AppContext as _, Context, Window};

impl TaskPanel {
    pub(in crate::employee) fn new_with_selection(
        selected: Option<TaskId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut panel = Self::new(window, cx);
        panel.selected = selected;
        panel
    }

    #[cfg(feature = "agent")]
    pub(in crate::employee) fn new_for_employee(
        employee_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut panel = Self::new(window, cx);
        panel.assignee_filter = match employee_id {
            Some(id) => AssigneeFilter::Employee(id),
            None => AssigneeFilter::All,
        };
        panel
    }

    pub(in crate::employee) fn select_task(&mut self, task_id: TaskId, cx: &mut Context<Self>) {
        self.selected = Some(task_id);
        self.notice = None;
        self.project_check = None;
        self.detail_scroll.set_offset(Default::default());
        self.reload(cx);
        cx.notify();
    }

    #[cfg(feature = "agent")]
    pub(in crate::employee) fn set_employee_filter(
        &mut self,
        employee_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.assignee_filter = match employee_id {
            Some(id) => AssigneeFilter::Employee(id),
            None => AssigneeFilter::All,
        };
        self.selected = None;
        self.reload(cx);
        cx.notify();
    }
}

impl EmployeeView {
    pub(in crate::employee) fn open_task_panel_at_task(
        &mut self,
        task_id: TaskId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.panel = None;
        self.document_panel = None;
        self.asset_panel = None;
        self.skill_market_panel = None;
        self.plugin_panel = None;
        self.project_canvas = None;
        self.project_diff = None;
        if let Some(panel) = self.task_panel.clone() {
            panel.update(cx, |panel, cx| panel.select_task(task_id, cx));
            self.focus.focus(window, cx);
            cx.notify();
            return;
        }
        self.panel = None;
        self.document_panel = None;
        self.asset_panel = None;
        self.skill_market_panel = None;
        self.plugin_panel = None;
        self.project_canvas = None;
        self.project_diff = None;
        self.focus.focus(window, cx);
        let panel = cx.new(|cx| TaskPanel::new_with_selection(Some(task_id), window, cx));
        cx.subscribe_in(
            &panel,
            window,
            |view, source, event: &TaskPanelEvent, window, cx| {
                if view.task_panel.as_ref() != Some(source) {
                    return;
                }
                if matches!(event, TaskPanelEvent::Close) {
                    view.close_side_panels(None, window, cx);
                }
            },
        )
        .detach();
        self.task_panel = Some(panel);
        cx.notify();
    }
}

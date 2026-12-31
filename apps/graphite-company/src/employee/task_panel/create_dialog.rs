//! Create-task dialog: document references, ready toggle and submit path.

use super::{
    TaskPanel,
    actions::{TaskAction, TaskSnapshot},
    create::CreateTaskInput,
};
use crate::company_workbench::model::Priority;
use gpui_kit::{
    AnyElement, Context, Focusable as _, FontWeight, IntoElement, ParentElement, ScrollHandle,
    Styled, Window,
    component::{Theme, h_flex, input::Input, input::InputState, v_flex},
    div,
    prelude::*,
    px,
};
use graphite_company_model::CanvasRef;
use pg_canvas_ui::scroll::floating_scrollbar;

pub(super) struct CreateTaskDialog {
    pub(super) title: gpui_kit::Entity<InputState>,
    pub(super) department: Option<String>,
    pub(super) assignee: Option<String>,
    pub(super) project: Option<String>,
    pub(super) documents: Vec<CanvasRef>,
    pub(super) priority: Priority,
    pub(super) ready: bool,
    pub(super) doc_scroll: ScrollHandle,
}

impl TaskPanel {
    pub(super) fn open_create_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("任务标题"));
        title.focus_handle(cx).focus(window, cx);
        self.create_dialog = Some(CreateTaskDialog {
            title,
            department: None,
            assignee: None,
            project: None,
            documents: Vec::new(),
            priority: Priority::Normal,
            ready: false,
            doc_scroll: ScrollHandle::new(),
        });
        self.notice = None;
        self.lanes_open = false;
        cx.notify();
    }

    pub(super) fn submit_create(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = &self.create_dialog else {
            return;
        };
        let title = dialog.title.read(cx).value().trim().to_owned();
        if title.is_empty() {
            self.notice = Some(Err("请填写任务标题".into()));
            cx.notify();
            return;
        }
        let input = CreateTaskInput {
            title,
            department: dialog.department.clone(),
            assignee: dialog.assignee.clone(),
            project: dialog.project.clone(),
            documents: dialog.documents.clone(),
            priority: dialog.priority,
            ready: dialog.ready,
        };
        self.run_action(TaskAction::Create(Box::new(input)), cx);
    }

    pub(super) fn create_dialog_overlay(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(dialog) = &self.create_dialog else {
            return div().into_any_element();
        };
        let snapshot = self
            .snapshot
            .as_ref()
            .and_then(|result| result.as_ref().ok());
        let departments: Vec<(String, String)> = snapshot
            .map(|snapshot| {
                let mut departments = snapshot.departments.clone();
                departments.sort_by_key(|department| department.id);
                departments
                    .into_iter()
                    .map(|department| {
                        (
                            department.id.to_string(),
                            format!("{} · {}", department.name, department.id),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let projects: Vec<(String, String)> = snapshot
            .map(|snapshot: &TaskSnapshot| {
                snapshot
                    .project_choices()
                    .into_iter()
                    .map(|(id, project)| (id.to_owned(), project.name.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let employees: Vec<(String, String)> = match (snapshot, dialog.department.as_deref()) {
            (Some(snapshot), Some(_)) => snapshot
                .employees
                .iter()
                .filter(|profile| {
                    snapshot
                        .employee_in_department(&profile.employee_id, dialog.department.as_deref())
                })
                .map(|profile| {
                    (
                        profile.employee_id.clone(),
                        format!("{} · {}", profile.display_number, profile.name),
                    )
                })
                .collect(),
            _ => Vec::new(),
        };

        let mut department_chips = h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(4.))
            .items_center()
            .child(self.option_chip(
                "task-create-department-none".into(),
                "未设置".into(),
                dialog.department.is_none(),
                cx,
                |panel, cx| {
                    if let Some(dialog) = panel.create_dialog.as_mut() {
                        dialog.department = None;
                        dialog.assignee = None;
                    }
                    cx.notify();
                },
            ));
        for (id, label) in &departments {
            let active = dialog.department.as_deref() == Some(id.as_str());
            let next = id.clone();
            department_chips = department_chips.child(self.option_chip(
                format!("task-create-department-{id}"),
                label.clone(),
                active,
                cx,
                move |panel, cx| {
                    if let Some(dialog) = panel.create_dialog.as_mut() {
                        dialog.department = Some(next.clone());
                        dialog.assignee = None;
                    }
                    cx.notify();
                },
            ));
        }

        let mut assignee_chips = h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(4.))
            .items_center()
            .child(self.option_chip(
                "task-create-assignee-none".into(),
                "未分派".into(),
                dialog.assignee.is_none(),
                cx,
                |panel, cx| {
                    if let Some(dialog) = panel.create_dialog.as_mut() {
                        dialog.assignee = None;
                    }
                    cx.notify();
                },
            ));
        for (id, label) in &employees {
            let active = dialog.assignee.as_deref() == Some(id.as_str());
            let next = id.clone();
            assignee_chips = assignee_chips.child(self.option_chip(
                format!("task-create-assignee-{id}"),
                label.clone(),
                active,
                cx,
                move |panel, cx| {
                    if let Some(dialog) = panel.create_dialog.as_mut() {
                        dialog.assignee = Some(next.clone());
                    }
                    cx.notify();
                },
            ));
        }
        let assignee_control = if dialog.department.is_none() {
            div()
                .text_size(px(11.))
                .text_color(theme.muted_foreground)
                .child("先设置部门，再从该部门员工中分派负责人；禁止跨部门分派。")
                .into_any_element()
        } else {
            assignee_chips.into_any_element()
        };

        let mut project_chips = h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(4.))
            .items_center()
            .child(self.option_chip(
                "task-create-project-none".into(),
                "无项目".into(),
                dialog.project.is_none(),
                cx,
                |panel, cx| {
                    if let Some(dialog) = panel.create_dialog.as_mut() {
                        dialog.project = None;
                    }
                    cx.notify();
                },
            ));
        for (id, name) in &projects {
            let active = dialog.project.as_deref() == Some(id.as_str());
            let next = id.clone();
            project_chips = project_chips.child(self.option_chip(
                format!("task-create-project-{id}"),
                format!("{id} · {name}"),
                active,
                cx,
                move |panel, cx| {
                    if let Some(dialog) = panel.create_dialog.as_mut() {
                        dialog.project = Some(next.clone());
                    }
                    cx.notify();
                },
            ));
        }

        let documents: Vec<(CanvasRef, String)> = snapshot
            .map(|snapshot| {
                snapshot
                    .documents
                    .iter()
                    .map(|choice| (choice.reference, choice.title.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let mut document_chips = h_flex().w_full().flex_wrap().gap(px(4.)).items_center();
        for (reference, title) in &documents {
            let selected_ref = *reference;
            let active = dialog.documents.contains(&selected_ref);
            document_chips = document_chips.child(self.option_chip(
                format!("task-create-document-{}", reference.node_id),
                title.clone(),
                active,
                cx,
                move |panel, cx| {
                    if let Some(dialog) = panel.create_dialog.as_mut() {
                        if let Some(index) = dialog
                            .documents
                            .iter()
                            .position(|item| *item == selected_ref)
                        {
                            dialog.documents.remove(index);
                        } else {
                            dialog.documents.push(selected_ref);
                        }
                    }
                    cx.notify();
                },
            ));
        }
        let documents_control = if documents.is_empty() {
            div()
                .text_size(px(11.))
                .text_color(theme.muted_foreground)
                .child("暂无公司文档；不关联文档时可改为关联项目。")
                .into_any_element()
        } else {
            let mut boxed = v_flex().w_full().gap(px(4.)).child(
                div()
                    .relative()
                    .w_full()
                    .max_h(px(112.))
                    .child(
                        div()
                            .id("task-create-doc-scroll")
                            .w_full()
                            .max_h(px(112.))
                            .overflow_y_scroll()
                            .track_scroll(&dialog.doc_scroll)
                            .child(document_chips),
                    )
                    .child(floating_scrollbar(&dialog.doc_scroll, cx)),
            );
            if !dialog.documents.is_empty() {
                boxed = boxed.child(
                    h_flex()
                        .w_full()
                        .gap(px(6.))
                        .items_center()
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(theme.muted_foreground)
                                .child(format!("已选 {} 篇文档", dialog.documents.len())),
                        )
                        .child(self.mini_button(
                            "task-create-doc-clear".into(),
                            "清空",
                            theme,
                            cx,
                            |panel, cx| {
                                if let Some(dialog) = panel.create_dialog.as_mut() {
                                    dialog.documents.clear();
                                }
                                cx.notify();
                            },
                        )),
                );
            }
            boxed.into_any_element()
        };

        let mut priority_chips = h_flex().w_full().flex_wrap().gap(px(4.)).items_center();
        for priority in Priority::ALL.into_iter().rev() {
            let active = dialog.priority == priority;
            priority_chips = priority_chips.child(self.option_chip(
                format!("task-create-priority-{}", priority.as_str()),
                priority.label().to_owned(),
                active,
                cx,
                move |panel, cx| {
                    if let Some(dialog) = panel.create_dialog.as_mut() {
                        dialog.priority = priority;
                    }
                    cx.notify();
                },
            ));
        }

        let error = match &self.notice {
            Some(Err(message)) => Some(message.clone()),
            _ => None,
        };
        let body = v_flex()
            .w_full()
            .gap(px(10.))
            .child(form_field(
                "标题",
                theme,
                div()
                    .w_full()
                    .child(Input::new(&dialog.title))
                    .into_any_element(),
            ))
            .child(form_field(
                "部门",
                theme,
                department_chips.into_any_element(),
            ))
            .child(form_field("负责人", theme, assignee_control))
            .child(form_field(
                "项目",
                theme,
                v_flex()
                    .w_full()
                    .gap(px(4.))
                    .child(project_chips.into_any_element())
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme.muted_foreground)
                            .child("任务标记为待开始前需要关联项目或文档。"),
                    )
                    .into_any_element(),
            ))
            .child(form_field("文档", theme, documents_control))
            .child(form_field(
                "状态",
                theme,
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap(px(4.))
                    .items_center()
                    .child(self.option_chip(
                        "task-create-status-proposed".into(),
                        "已提出".into(),
                        !dialog.ready,
                        cx,
                        |panel, cx| {
                            if let Some(dialog) = panel.create_dialog.as_mut() {
                                dialog.ready = false;
                            }
                            cx.notify();
                        },
                    ))
                    .child(self.option_chip(
                        "task-create-status-ready".into(),
                        "待开始".into(),
                        dialog.ready,
                        cx,
                        |panel, cx| {
                            if let Some(dialog) = panel.create_dialog.as_mut() {
                                dialog.ready = true;
                            }
                            cx.notify();
                        },
                    ))
                    .into_any_element(),
            ))
            .child(form_field(
                "优先级",
                theme,
                priority_chips.into_any_element(),
            ))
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
                        "task-create-cancel",
                        "取消",
                        false,
                        cx,
                        |panel, cx| {
                            panel.create_dialog = None;
                            panel.notice = None;
                            cx.notify();
                        },
                    ))
                    .child(self.action_button(
                        "task-create-submit",
                        "创建任务",
                        true,
                        cx,
                        |panel, cx| panel.submit_create(cx),
                    )),
            )
            .into_any_element();
        self.modal_frame(
            theme,
            "新增任务",
            "在任务画布创建任务节点；创建后可直接在看板中查看与流转。",
            body,
        )
    }
}

fn form_field(label: &'static str, theme: &Theme, control: AnyElement) -> AnyElement {
    v_flex()
        .w_full()
        .gap(px(5.))
        .child(
            div()
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.muted_foreground)
                .child(label),
        )
        .child(control)
        .into_any_element()
}

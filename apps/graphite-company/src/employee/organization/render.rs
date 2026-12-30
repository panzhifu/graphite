use pg_canvas_ui::scroll::floating_scrollbar;

use super::{Change, Form, Management, ManagementEvent, Organization, Save};
use gpui_kit::{
    App, Context, ElementId, Entity, FontWeight, SharedString, TestSupportExt, Window,
    assets::IconName,
    component::{
        ActiveTheme, Icon, Sizable, h_flex,
        input::{Escape, Input, InputState},
        v_flex,
    },
    div,
    prelude::*,
    px,
};

#[derive(Clone, Copy)]
enum Style {
    Soft,
    Solid,
    Plain,
    Danger,
}

fn title(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(15.))
        .child(text.into())
}

fn note(text: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    div()
        .text_size(px(12.))
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

fn section(cx: &App) -> gpui_kit::Div {
    v_flex()
        .w_full()
        .gap(px(11.))
        .border_t_1()
        .border_color(cx.theme().border)
        .pt(px(15.))
}

fn department(org: &Organization, id: i64) -> &str {
    org.departments
        .iter()
        .find(|d| d.id == id)
        .map_or("未找到部门", |d| &d.name)
}

impl Management {
    fn button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        style: Style,
        cx: &Context<Self>,
        click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let hover = match style {
            Style::Solid => theme.primary_hover,
            Style::Danger => theme.danger.alpha(0.22),
            _ => theme.primary.alpha(0.13),
        };
        let b = div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .h(px(29.))
            .px(px(10.))
            .rounded(px(7.))
            .max_w_full()
            .text_size(px(12.))
            .child(div().truncate().child(label.into()));
        let b = match style {
            Style::Soft => b.bg(theme.primary.alpha(0.07)).text_color(theme.primary),
            Style::Solid => b.bg(theme.primary).text_color(theme.primary_foreground),
            Style::Plain => b.text_color(theme.muted_foreground),
            Style::Danger => b.bg(theme.danger.alpha(0.12)).text_color(theme.danger),
        };
        b.when(self.busy, |b| b.opacity(0.5))
            .when(!self.busy, |b| {
                b.cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !this.busy {
                            this.focus.focus(window, cx);
                            click(this, window, cx);
                        }
                    }))
            })
            .test_support()
    }

    fn overview(&self, org: &Organization, cx: &Context<Self>) -> impl IntoElement {
        let mut staff = section(cx).child(
            h_flex()
                .justify_between()
                .child(title(format!("汇报关系 · {}", org.staff.len())))
                .child(self.button(
                    "org-add-trial",
                    "＋ 登记试用员工",
                    Style::Solid,
                    cx,
                    |d, w, c| d.begin(Change::Trial, w, c),
                )),
        );
        for person in &org.staff {
            let id = person.employee_id.clone();
            let supervisor = person
                .edit
                .manager_id
                .as_ref()
                .and_then(|m| org.staff.iter().find(|p| &p.employee_id == m))
                .map_or_else(
                    || org.root.clone(),
                    |p| format!("{} · {}", p.edit.name, p.display_number),
                );
            let person_id = id.clone();
            staff = staff.child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(person.edit.name.clone()),
                                    )
                                    .child(note(person.display_number.clone(), cx)),
                            )
                            .child(note(format!("汇报给 {supervisor}"), cx)),
                    )
                    .child(self.button(
                        format!("org-person-{id}"),
                        "档案",
                        Style::Soft,
                        cx,
                        move |_, _, c| c.emit(ManagementEvent::Employee(person_id.clone())),
                    ))
                    .when(id != "GH-0000", |row| {
                        let id = id.clone();
                        let name = person.edit.name.clone();
                        row.child(self.button(
                            format!("org-dismiss-{id}"),
                            "辞退",
                            Style::Danger,
                            cx,
                            move |d, w, c| {
                                d.begin(
                                    Change::Dismiss {
                                        id: id.clone(),
                                        name: name.clone(),
                                    },
                                    w,
                                    c,
                                )
                            },
                        ))
                    }),
            );
        }
        let mut departments = section(cx).child(
            h_flex()
                .justify_between()
                .child(title(format!("部门 · {}", org.departments.len())))
                .child(self.button(
                    "org-add-dept",
                    "＋ 新建部门",
                    Style::Soft,
                    cx,
                    |d, w, c| d.begin(Change::Department(None), w, c),
                )),
        );
        for item in &org.departments {
            let id = item.id;
            let expected = item.clone();
            let delete_target = item.clone();
            let parent = item
                .parent_id
                .map_or(org.root.as_str(), |p| department(org, p));
            let supervisor = item
                .supervisor_employee_id
                .as_ref()
                .map(|id| {
                    org.staff
                        .iter()
                        .find(|person| &person.employee_id == id)
                        .map_or_else(
                            || id.clone(),
                            |person| format!("{} · {id}", person.edit.name),
                        )
                })
                .unwrap_or_else(|| "未设置".into());
            let supervisor_current = item.supervisor_employee_id.clone();
            departments = departments.child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(item.name.clone())
                            .child(note(format!("上级 · {parent} · 总管 · {supervisor}"), cx)),
                    )
                    .child(self.button(
                        ("org-dept-supervisor", id as usize),
                        "设总管",
                        Style::Soft,
                        cx,
                        move |d, w, c| {
                            d.begin(
                                Change::Supervisor {
                                    department_id: id,
                                    current: supervisor_current.clone(),
                                },
                                w,
                                c,
                            )
                        },
                    ))
                    .child(self.button(
                        ("org-dept", id as usize),
                        "编辑",
                        Style::Plain,
                        cx,
                        move |d, w, c| d.begin(Change::Department(Some(expected.clone())), w, c),
                    ))
                    .child(self.button(
                        ("org-dept-delete", id as usize),
                        "删除",
                        Style::Danger,
                        cx,
                        move |d, w, c| {
                            d.begin(Change::DeleteDepartment(delete_target.clone()), w, c)
                        },
                    )),
            );
        }
        let mut roles = section(cx).child(
            h_flex()
                .justify_between()
                .child(title(format!("岗位 · {}", org.roles.len())))
                .child(self.button(
                    "org-add-role",
                    "＋ 新建岗位",
                    Style::Soft,
                    cx,
                    |d, w, c| d.begin(Change::Role(None), w, c),
                )),
        );
        for item in &org.roles {
            let id = item.id.clone();
            let expected = item.clone();
            roles = roles.child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(item.title.clone())
                            .child(note(
                                format!("{} · {}", department(org, item.department_id), id),
                                cx,
                            )),
                    )
                    .child(self.button(
                        format!("org-role-{id}"),
                        "编辑",
                        Style::Plain,
                        cx,
                        move |d, w, c| d.begin(Change::Role(Some(expected.clone())), w, c),
                    )),
            );
        }

        let root = org.root.clone();
        v_flex()
            .w_full()
            .gap(px(17.))
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(note("组织顶层", cx))
                            .child(title(org.root.clone())),
                    )
                    .child(self.button(
                        "org-root",
                        "修改名称",
                        Style::Plain,
                        cx,
                        move |d, w, c| d.begin(Change::Root(root.clone()), w, c),
                    )),
            )
            .child(staff)
            .child(departments)
            .child(roles)
    }

    fn editor(&self, form: &Form, org: &Organization, cx: &Context<Self>) -> impl IntoElement {
        let field = |label: &'static str, id: &'static str, input: &Entity<InputState>| {
            v_flex().gap_1().child(note(label, cx)).child(
                div()
                    .id(id)
                    .w_full()
                    .child(Input::new(input).small().disabled(self.busy))
                    .test_support(),
            )
        };
        if let Change::Dismiss { id, name } = &form.kind {
            return v_flex()
                .gap_3()
                .w_full()
                .child(title("辞退员工"))
                .child(note(
                    format!("确认辞退 {name}（{id}）？软辞退会保留员工节点、工号、形象、标签、记忆和历史，只从员工画布与组织列表隐藏，并禁止该员工继续使用 Agent。"),
                    cx,
                ))
                .child(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .child(self.button("org-cancel", "取消", Style::Plain, cx, |d, _, c| {
                            d.back(c)
                        }))
                        .child(self.button("org-confirm-dismiss", "确认辞退", Style::Danger, cx, |d, _, c| {
                            d.save(c)
                        })),
                );
        }
        if let Change::DeleteDepartment(department) = &form.kind {
            return v_flex()
                .gap_3()
                .w_full()
                .child(title("删除部门"))
                .child(note(
                    format!("确认删除部门「{}」？没有子部门、员工、岗位引用和未结束任务的部门才能删除，删除后不可恢复。", department.name),
                    cx,
                ))
                .child(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .child(self.button("org-cancel", "取消", Style::Plain, cx, |d, _, c| {
                            d.back(c)
                        }))
                        .child(self.button("org-confirm-delete-department", "确认删除", Style::Danger, cx, |d, _, c| {
                            d.save(c)
                        })),
                );
        }
        let (heading, label) = match form.kind {
            Change::Root(_) => ("修改组织顶层", "顶层名称"),
            Change::Trial => ("登记试用员工", "姓名"),
            Change::Department(None) => ("新建部门", "部门名称"),
            Change::Department(Some(_)) => ("编辑部门", "部门名称"),
            Change::Supervisor { .. } => ("设置部门总管", "部门总管工号"),
            Change::Role(None) => ("新建岗位", "岗位名称"),
            Change::Role(Some(_)) => ("编辑岗位", "岗位名称"),
            Change::Dismiss { .. } | Change::DeleteDepartment(_) => unreachable!("handled above"),
        };
        let mut body = v_flex()
            .gap_3()
            .w_full()
            .child(title(heading))
            .child(field(label, "org-name", &form.name));
        match &form.kind {
            Change::Trial => {
                body=body.child(field("试用方向（可留空）","org-extra",&form.extra))
                    .child(note(format!("只在试用库登记，工号自动分配。初始汇报给 {}，不分配部门和岗位，不启动 Agent。",org.root),cx));
            }
            Change::Root(_)
            | Change::Dismiss { .. }
            | Change::DeleteDepartment(_)
            | Change::Supervisor { .. } => {}
            Change::Department(_) | Change::Role(_) => {
                let is_role = matches!(form.kind, Change::Role(_));
                if let Change::Role(role) = &form.kind {
                    body = if let Some(role) = role {
                        body.child(note(format!("岗位标识 · {}", role.id), cx))
                    } else {
                        body.child(field(
                            "稳定岗位标识（小写字母、数字和短横线）",
                            "org-extra",
                            &form.extra,
                        ))
                    };
                }
                let mut choices = div().flex().flex_wrap().gap_2();
                if !is_role {
                    choices = choices.child(self.button(
                        "org-parent-root",
                        format!("顶层 · {}", org.root),
                        selected(form.department.is_none()),
                        cx,
                        |d, _, c| d.choose(None, c),
                    ));
                }
                for dept in &org.departments {
                    let id = dept.id;
                    if matches!(&form.kind,Change::Department(Some(current)) if current.id==id) {
                        continue;
                    }
                    choices = choices.child(self.button(
                        ("org-parent", id as usize),
                        dept.name.clone(),
                        selected(form.department == Some(id)),
                        cx,
                        move |d, _, c| d.choose(Some(id), c),
                    ));
                }
                body = body
                    .child(note(
                        if is_role {
                            "归属部门"
                        } else {
                            "上级部门"
                        },
                        cx,
                    ))
                    .child(choices);
                if is_role && org.departments.is_empty() {
                    body = body.child(note("请先新建部门。", cx));
                }
            }
        }
        body.child(
            h_flex()
                .justify_end()
                .gap_2()
                .child(
                    self.button("org-cancel", "取消", Style::Plain, cx, |d, _, c| {
                        d.back(c)
                    }),
                )
                .child(self.button("org-save", "保存", Style::Solid, cx, |d, _, c| d.save(c))),
        )
    }

    fn choose(&mut self, id: Option<i64>, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.form {
            form.department = id;
            self.feedback = None;
            cx.notify();
        }
    }
}

fn selected(active: bool) -> Style {
    if active { Style::Solid } else { Style::Soft }
}

impl Render for Management {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let mut body = v_flex().w_full().p(px(22.)).gap_3();
        if let Some(org) = &self.organization {
            body = if let Some(form) = &self.form {
                body.child(self.editor(form, org, cx))
            } else {
                body.child(self.overview(org, cx))
            };
        }
        let mut header = h_flex()
            .w_full()
            .gap_2()
            .flex_shrink_0()
            .px(px(22.))
            .h(px(64.))
            .border_b_1()
            .border_color(theme.border)
            .child(Icon::new(IconName::Network).size(px(18.)))
            .child(title("组织管理"))
            .child(div().flex_1());
        if self.form.is_none() {
            header =
                header.child(
                    self.button("org-refresh", "刷新", Style::Soft, cx, |d, _, c| {
                        d.run(Some(Save::Refresh), c)
                    }),
                );
        }
        header = header.child(self.button(
            "org-close",
            if self.form.is_some() {
                "返回"
            } else {
                "关闭"
            },
            Style::Plain,
            cx,
            |d, _, c| d.back(c),
        ));
        let mut root = v_flex()
            .id("org-panel")
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Escape, _, c| this.back(c)))
            .on_key_down(cx.listener(|this, event: &gpui_kit::KeyDownEvent, _, c| {
                if event.keystroke.key == "escape" {
                    this.back(c)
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
            .child(header);
        if let Some(result) = &self.feedback {
            let (text, color) = match result {
                Ok(s) => (s, theme.foreground),
                Err(s) => (s, theme.danger),
            };
            root = root.child(
                div()
                    .flex_shrink_0()
                    .px(px(22.))
                    .py_2()
                    .text_size(px(12.))
                    .text_color(color)
                    .bg(theme.muted)
                    .child(text.clone()),
            );
        } else if self.busy {
            root = root.child(div().px(px(22.)).py_2().child(note("正在同步组织…", cx)));
        }
        root.child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(
                    div()
                        .id("org-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .child(body),
                )
                .child(floating_scrollbar(&self.scroll, cx)),
        )
        .test_support()
    }
}

use super::{
    Action, Drawer, Edit,
    controls::{Tone, detail, heading},
    field, text,
};
use gpui_kit::{
    Context, Entity, Window,
    component::{ActiveTheme, h_flex, input::InputState, v_flex},
    div,
    prelude::*,
};
use pg_employee::directory::compat::{Organization, RoleInfo, StaffEdit};

pub(super) struct Form {
    expected: StaffEdit,
    display_number: Entity<InputState>,
    name: Entity<InputState>,
    direction: Entity<InputState>,
    acting: Entity<InputState>,
    skills: Entity<InputState>,
    manager: Option<String>,
    roles: Vec<String>,
}

fn title(org: &Organization, role: &RoleInfo) -> String {
    let department = org
        .departments
        .iter()
        .find(|d| d.id == role.department_id)
        .map_or("", |d| d.name.as_str());
    format!("{} · {}", department, role.title)
}

pub(super) fn role_names(org: &Organization, id: &str) -> String {
    let Some(person) = org.staff.iter().find(|person| person.employee_id == id) else {
        return "未设置".into();
    };
    if person.edit.role_ids.is_empty() {
        return "暂无岗位".to_owned();
    }
    person
        .edit
        .role_ids
        .iter()
        .map(|key| {
            org.roles
                .iter()
                .find(|r| r.id == *key)
                .map_or_else(|| key.clone(), |role| title(org, role))
        })
        .collect::<Vec<_>>()
        .join("、")
}

impl Drawer {
    pub(super) fn start_staff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(person) = self.data.as_ref().and_then(|d| {
            d.organization
                .staff
                .iter()
                .find(|p| p.employee_id == self.person.id)
        }) else {
            return;
        };
        let original = person.edit.clone();
        let mut input = |hint, value: String| {
            let input = field(hint, window, cx);
            input.update(cx, |input, cx| input.set_value(value, window, cx));
            input
        };
        let form = Form {
            display_number: input("展示编号（GH-xxxx）", person.display_number.clone()),
            name: input("姓名", original.name.clone()),
            direction: input("可留空", original.direction.clone()),
            acting: input("可留空", original.acting.clone().unwrap_or_default()),
            skills: input("多个技能标识用逗号分隔", original.skills.join(", ")),
            manager: original.manager_id.clone(),
            roles: original.role_ids.clone(),
            expected: original,
        };
        self.scroll.set_offset(Default::default());
        self.edit(Edit::Staff(form), window, cx);
    }

    pub(super) fn staff_form(
        &self,
        form: &Form,
        org: &Organization,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let line = |label: &'static str, id: &'static str, input: &Entity<InputState>| {
            v_flex()
                .gap_1()
                .child(detail(label, cx))
                .child(self.input(id, input))
        };
        let mut managers = div().flex().flex_wrap().gap_1().child(self.button(
            "staff-root",
            org.root.clone(),
            tone(form.manager.is_none()),
            cx,
            |d, _, c| {
                if let Some(Edit::Staff(form)) = &mut d.edit {
                    form.manager = None;
                    c.notify()
                }
            },
        ));
        for p in org.staff.iter().filter(|p| p.employee_id != self.person.id) {
            let id = p.employee_id.clone();
            managers = managers.child(self.button(
                format!("manager-{id}"),
                format!("{} · {id}", p.edit.name),
                tone(form.manager.as_ref() == Some(&id)),
                cx,
                move |d, _, c| {
                    if let Some(Edit::Staff(form)) = &mut d.edit {
                        form.manager = Some(id.clone());
                        c.notify()
                    }
                },
            ));
        }
        let mut roles = v_flex().w_full().gap_1();
        for role in &org.roles {
            let id = role.id.clone();
            let selected = form.roles.contains(&id);
            roles = roles.child(
                h_flex()
                    .gap_2()
                    .child(self.button(
                        format!("staff-role-{id}"),
                        if selected { "已选" } else { "选择" },
                        tone(selected),
                        cx,
                        move |d, _, c| {
                            if let Some(Edit::Staff(form)) = &mut d.edit {
                                if form.roles.contains(&id) {
                                    form.roles.retain(|r| *r != id)
                                } else {
                                    form.roles.push(id.clone())
                                }
                                c.notify()
                            }
                        },
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(title(org, role))
                            .child(detail(role.id.clone(), cx)),
                    ),
            );
        }
        v_flex()
            .w_full()
            .gap_3()
            .child(heading("编辑个人档案"))
            .child(line(
                "展示编号",
                "staff-display-number",
                &form.display_number,
            ))
            .child(line("姓名", "staff-name", &form.name))
            .child(line("工作方向", "staff-direction", &form.direction))
            .child(line("暂代职责", "staff-acting", &form.acting))
            .child(line("技能标识 · 用逗号分隔", "staff-skills", &form.skills))
            .child(
                v_flex()
                    .gap_1()
                    .child(detail("汇报对象 · 单选", cx))
                    .child(managers),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(detail("岗位 · 可多选或留空，不影响正式部门", cx))
                    .child(roles),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(self.cancel_button(cx))
                    .child(self.button(
                        "save-staff",
                        "保存档案",
                        Tone::Solid,
                        cx,
                        Self::save_staff,
                    )),
            )
    }

    fn save_staff(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(Edit::Staff(form)) = &self.edit else {
            return;
        };
        let acting = text(&form.acting, cx);
        let edit = StaffEdit {
            name: text(&form.name, cx),
            direction: text(&form.direction, cx),
            acting: (!acting.is_empty()).then_some(acting),
            manager_id: form.manager.clone(),
            role_ids: form.roles.clone(),
            skills: text(&form.skills, cx)
                .split([',', '，', '、'])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect(),
        };
        let display_number = text(&form.display_number, cx);
        self.request(
            Action::Staff(Box::new((form.expected.clone(), edit, display_number))),
            cx,
        );
    }
}

fn tone(selected: bool) -> Tone {
    if selected { Tone::Solid } else { Tone::Soft }
}

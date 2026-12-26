use super::{
    Action, Drawer, Edit, Kind, Snapshot, Tag, TagForm,
    controls::{Tone, badge, detail, heading},
    field, text,
};
use gpui_kit::{
    App, Context, FontWeight, Window,
    component::{ActiveTheme, h_flex, v_flex},
    div,
    prelude::*,
    px,
};

fn fact(label: &'static str, value: impl Into<String>, cx: &App) -> impl IntoElement {
    h_flex()
        .w_full()
        .items_start()
        .gap(px(10.))
        .child(div().w(px(54.)).flex_shrink_0().child(detail(label, cx)))
        .child(div().flex_1().min_w_0().child(value.into()))
}

impl Drawer {
    pub(super) fn details(&self, data: &Snapshot, cx: &mut Context<Self>) -> impl IntoElement {
        let profile = &data.profile;
        let department = profile.department.as_deref().unwrap_or("未分配");
        let mut section = v_flex()
            .w_full()
            .gap(px(10.))
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .justify_between()
                    .child(heading(if profile.status == "试用" {
                        "试用档案"
                    } else {
                        "员工档案"
                    }))
                    .when(!self.person.start_date.is_empty(), |row| {
                        row.child(detail(format!("{} 入职", self.person.start_date), cx))
                    }),
            )
            .child(fact(
                if profile.status == "试用" {
                    "试用方向"
                } else {
                    "工作方向"
                },
                if profile.direction.is_empty() {
                    "暂未设置"
                } else {
                    &profile.direction
                },
                cx,
            ))
            .child(fact("汇报对象", &profile.reports_to, cx));
        if let Some(acting) = &profile.acting {
            section = section.child(fact("暂代职责", acting, cx));
        }
        section = section.child(fact(
            "当前岗位",
            super::staff::role_names(&data.organization, &profile.employee_id),
            cx,
        ));
        let editing = matches!(self.edit, Some(Edit::Department));
        section = section.child(
            h_flex()
                .w_full()
                .justify_between()
                .child(div().flex_1().child(fact("正式部门", department, cx)))
                .when(self.edit.is_none(), |row| {
                    row.child(
                        self.button("change-dept", "调整", Tone::Soft, cx, |d, w, c| {
                            d.edit(Edit::Department, w, c)
                        }),
                    )
                })
                .when(editing, |row| row.child(self.cancel_button(cx))),
        );
        if editing {
            section = section.child(
                v_flex()
                    .w_full()
                    .gap_2()
                    .child(div().flex().flex_wrap().gap_2().children(
                        data.organization.departments.iter().map(|department_info| {
                            let name = &department_info.name;
                            let selected = name == department;
                            let name = name.clone();
                            self.button(
                                ("department", department_info.id as usize),
                                name.clone(),
                                if selected { Tone::Solid } else { Tone::Soft },
                                cx,
                                move |d, _, c| d.request(Action::Department(Some(name.clone())), c),
                            )
                        }),
                    ))
                    .child(
                        h_flex()
                            .justify_between()
                            .child(detail("选择后立即生效，不改变任职状态。", cx))
                            .child(self.button(
                                "clear-dept",
                                "清空归属",
                                Tone::Plain,
                                cx,
                                |d, _, c| d.request(Action::Department(None), c),
                            )),
                    ),
            );
        }
        let reviews = match self.person.reviews {
            0 => "暂无评审记录".into(),
            count => format!("{count} 条评审记录"),
        };
        let mut chips = h_flex().flex_1().min_w_0().flex_wrap().gap(px(4.));
        if self.person.skill_ids.is_empty() {
            chips = chips.child(detail("暂无记录", cx));
        }
        let theme = cx.theme();
        for (index, skill_id) in self.person.skill_ids.iter().enumerate() {
            let label = self
                .person
                .skills
                .get(index)
                .cloned()
                .unwrap_or_else(|| skill_id.clone());
            let skill_id = skill_id.clone();
            let label_for_open = label.clone();
            let owner = self.owner.clone();
            chips = chips.child(
                div()
                    .id(gpui_kit::ElementId::named_usize("drawer-skill", index))
                    .flex_shrink_0()
                    .cursor_pointer()
                    .rounded(px(5.))
                    .px(px(6.))
                    .py(px(1.))
                    .text_size(px(12.))
                    .bg(theme.primary.alpha(0.08))
                    .text_color(theme.primary)
                    .hover(|style| style.bg(theme.primary.alpha(0.16)))
                    .child(label)
                    .on_click(cx.listener(move |drawer, _, window, cx| {
                        drawer.focus.focus(window, cx);
                        let _ = owner.update(cx, |view, cx| {
                            view.open_skill_document(&skill_id, Some(&label_for_open), window, cx);
                        });
                    })),
            );
        }
        section
            .child(
                h_flex()
                    .w_full()
                    .items_start()
                    .gap(px(10.))
                    .child(div().w(px(54.)).flex_shrink_0().child(detail("技能", cx)))
                    .child(chips),
            )
            .child(fact("实绩", reviews, cx))
    }

    fn linked_tag(&self, tag: &Tag, cx: &Context<Self>) -> impl IntoElement {
        let id = tag.id;
        let mut info = v_flex()
            .min_w_0()
            .flex_1()
            .gap(px(2.))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tag.name.clone()),
            )
            .child(detail(tag.description.clone(), cx));
        if let Some(evidence) = &tag.evidence {
            info = info.child(detail(format!("评审凭证 · {evidence}"), cx));
        }
        h_flex()
            .w_full()
            .items_start()
            .gap(px(10.))
            .child(badge(Kind::from_key(&tag.kind).label(), cx))
            .child(info)
            .when(self.edit.is_none(), |row| {
                row.child(self.button(
                    ("unlink", id as usize),
                    "解除",
                    Tone::Plain,
                    cx,
                    move |d, _, cx| d.request(Action::RemoveTag(id), cx),
                ))
            })
    }

    pub(super) fn tags(&self, data: &Snapshot, cx: &Context<Self>) -> impl IntoElement {
        let mut section = v_flex().w_full().gap_3().child(
            h_flex()
                .w_full()
                .gap_2()
                .justify_between()
                .child(heading("员工标签"))
                .when(self.edit.is_none(), |row| {
                    row.child(self.button(
                        "add-tag",
                        "＋ 添加标签",
                        Tone::Soft,
                        cx,
                        |d, w, c| {
                            let filter = field("按名称或说明筛选已有标签", w, c);
                            c.subscribe_in(
                                &filter,
                                w,
                                |drawer,
                                 input,
                                 event: &gpui_kit::component::input::InputEvent,
                                 window,
                                 cx| {
                                    if let Some(Edit::Tag(form)) = &mut drawer.edit
                                        && &form.filter == input
                                        && matches!(
                                            event,
                                            gpui_kit::component::input::InputEvent::Change
                                        )
                                    {
                                        form.shared = None;
                                        form.evidence
                                            .update(cx, |input, c| input.set_value("", window, c));
                                        cx.notify();
                                    }
                                },
                            )
                            .detach();
                            let form = TagForm {
                                filter,
                                kind: Kind::Topic,
                                shared: None,
                                name: field("标签名称", w, c),
                                description: field("说明 · 全公司共用", w, c),
                                evidence: field("该员工的独立评审凭证", w, c),
                            };
                            d.edit(Edit::Tag(form), w, c);
                        },
                    ))
                }),
        );
        if let Some(Edit::Tag(form)) = &self.edit {
            section = section.child(self.tag_form(form, data, cx));
        }
        if data.profile.tags.is_empty() {
            section = section.child(detail("尚未关联标签", cx));
        }
        section.children(data.profile.tags.iter().map(|tag| self.linked_tag(tag, cx)))
    }

    fn tag_form(&self, form: &TagForm, data: &Snapshot, cx: &Context<Self>) -> impl IntoElement {
        let mut panel = v_flex()
            .w_full()
            .p_3()
            .gap_2()
            .bg(cx.theme().muted.alpha(0.45))
            .rounded(px(10.))
            .child(div().flex().flex_wrap().gap_1().children(
                [Kind::Topic, Kind::Identity, Kind::Direction, Kind::Verified].map(|kind| {
                    self.button(
                        kind.key(),
                        kind.label(),
                        if kind == form.kind {
                            Tone::Solid
                        } else {
                            Tone::Plain
                        },
                        cx,
                        move |d, w, c| {
                            if let Some(Edit::Tag(form)) = &mut d.edit
                                && form.kind != kind
                            {
                                form.kind = kind;
                                form.evidence.update(c, |v, c| v.set_value("", w, c));
                                d.notice = None;
                                c.notify();
                            }
                        },
                    )
                }),
            ));
        let term = text(&form.filter, cx).to_lowercase();
        let available: Vec<_> = data
            .dictionary
            .iter()
            .filter(|tag| {
                !data.profile.tags.iter().any(|have| have.id == tag.id)
                    && (term.is_empty()
                        || tag.name.to_lowercase().contains(&term)
                        || tag.description.to_lowercase().contains(&term))
            })
            .collect();
        panel = panel.child(self.input("tag-filter", &form.filter));
        if !available.is_empty() {
            panel = panel.child(detail("选择已有标签，或填写新标签", cx)).child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .children(available.iter().map(|tag| {
                        let id = tag.id;
                        let chosen = (*tag).clone();
                        self.button(
                            ("reuse-tag", id as usize),
                            tag.name.clone(),
                            if form.shared.as_ref().is_some_and(|t| t.id == id) {
                                Tone::Solid
                            } else {
                                Tone::Soft
                            },
                            cx,
                            move |d, w, c| {
                                if let Some(Edit::Tag(form)) = &mut d.edit {
                                    form.shared = form
                                        .shared
                                        .as_ref()
                                        .is_none_or(|t| t.id != id)
                                        .then(|| chosen.clone());
                                    form.evidence
                                        .update(c, |input, c| input.set_value("", w, c));
                                    d.notice = None;
                                    c.notify();
                                }
                            },
                        )
                    })),
            );
        } else if !term.is_empty() {
            panel = panel.child(detail("没有匹配的可用标签", cx));
        }
        if let Some(tag) = &form.shared {
            panel = panel.child(detail(tag.description.clone(), cx));
        } else {
            panel = panel
                .child(self.input("tag-name", &form.name))
                .child(self.input("tag-description", &form.description));
        }
        if form.kind == Kind::Verified {
            panel = panel
                .child(self.input("tag-evidence", &form.evidence))
                .child(detail("仅使用本人已有的独立评审凭证。", cx));
        }
        panel.child(
            h_flex()
                .justify_end()
                .gap_1()
                .child(self.cancel_button(cx))
                .child(self.button("save-tag", "关联标签", Tone::Solid, cx, Self::save_tag)),
        )
    }

    fn save_tag(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(Edit::Tag(form)) = &self.edit else {
            return;
        };
        let (name, description) = if let Some(tag) = &form.shared {
            (tag.name.clone(), tag.description.clone())
        } else {
            (text(&form.name, cx), text(&form.description, cx))
        };
        let evidence = (form.kind == Kind::Verified).then(|| text(&form.evidence, cx));
        if evidence.as_deref() == Some("") {
            self.notice = Some(Err("已验证专长需要该员工的独立评审凭证。".into()));
            cx.notify();
            return;
        }
        self.request(
            Action::Tag {
                shared: form.shared.as_ref().map(|tag| tag.id),
                kind: form.kind.key(),
                name,
                description,
                evidence,
            },
            cx,
        );
    }
}

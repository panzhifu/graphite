use super::{
    Action, Confirmation, Drawer, Edit, Memory, MemoryForm, Query, Snapshot,
    controls::{Tone, detail, heading, status_badge},
    field,
    requests::PAGE,
    text,
};
use gpui_kit::{
    Context, ElementId, FontWeight, TestSupportExt, Window,
    component::{ActiveTheme, h_flex, text::TextView, v_flex},
    div,
    prelude::*,
    px,
};
use std::time::{SystemTime, UNIX_EPOCH};

fn age(created_at: i64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    match i64::try_from(now)
        .unwrap_or_default()
        .saturating_sub(created_at)
    {
        ..0 => String::new(),
        0..60 => "刚刚".to_owned(),
        s @ 60..3600 => format!("{} 分钟前", s / 60),
        s @ 3600..86400 => format!("{} 小时前", s / 3600),
        s => format!("{} 天前", s / 86400),
    }
}

fn state(memory: &Memory) -> String {
    let label = match memory.status.as_str() {
        "verified" => "已核实".to_owned(),
        "pending" => "待核实".to_owned(),
        "superseded" => memory.superseded_by.map_or_else(
            || "已失效".to_owned(),
            |id| format!("已失效 · 由 #{id} 取代"),
        ),
        "disabled" => "已停用".to_owned(),
        _ => "状态未知".to_owned(),
    };
    if memory.archived {
        format!("{label} · 已归档")
    } else {
        label
    }
}

impl Drawer {
    pub(super) fn memories(&self, data: &Snapshot, cx: &Context<Self>) -> impl IntoElement {
        let mut section = v_flex().w_full().gap(px(10.)).child(
            h_flex()
                .w_full()
                .gap_2()
                .justify_between()
                .child(heading("工作记忆"))
                .when(self.edit.is_none(), |row| {
                    row.child(self.button(
                        "add-memory",
                        "＋ 录入记忆",
                        Tone::Soft,
                        cx,
                        Self::start_memory,
                    ))
                }),
        );
        if let Some(Edit::Memory(form)) = &self.edit {
            section = section.child(self.memory_form(form, cx));
        }
        let scope = |id: &'static str, label: &'static str, all: bool| {
            self.button(
                id,
                label,
                if self.query.all == all {
                    Tone::Soft
                } else {
                    Tone::Plain
                },
                cx,
                move |d, _, cx| d.search(all, cx),
            )
        };
        section = section
            .child(
                h_flex()
                    .gap_1()
                    .child(scope("scope-mine", "本人", false))
                    .child(scope("scope-all", "全员", true))
                    .when(self.query.all, |row| {
                        row.child(detail("请在本人档案中查看凭证", cx))
                    }),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(self.input("memory-query", &self.search)),
                    )
                    .child(
                        self.button("search-memory", "搜索", Tone::Solid, cx, |d, _, cx| {
                            d.search(d.query.all, cx)
                        }),
                    ),
            );
        if !self.query.term.is_empty() {
            section = section.child(
                h_flex()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(format!("“{}” 的结果", self.query.term)),
                    )
                    .child(
                        self.button("clear-search", "清除", Tone::Plain, cx, |d, w, c| {
                            d.search.update(c, |input, c| input.set_value("", w, c));
                            d.search(d.query.all, c);
                        }),
                    ),
            );
        }
        let memories = match &data.memories {
            Ok(results) => results,
            Err(reason) => {
                return section.child(div().text_color(cx.theme().danger).child(reason.clone()));
            }
        };
        if memories.is_empty() {
            section = section.child(detail(
                if self.query.term.is_empty() {
                    "暂无工作记忆"
                } else {
                    "没有匹配的记忆，请试试更短的关键词。"
                },
                cx,
            ));
        }
        let limit = self.query.limit.min(memories.len());
        let rows = &memories[..limit];
        section = section.children(rows.iter().map(|m| self.record(m, cx)));
        if memories.len() > limit {
            section = section.child(self.button(
                "more-memory",
                "查看更多",
                Tone::Plain,
                cx,
                |d, _, cx| {
                    d.query.limit = (d.query.limit + PAGE).min(50);
                    d.request(Action::Read, cx);
                },
            ));
        } else if limit == 50 {
            section = section.child(detail("最多显示 50 条，请缩小搜索范围。", cx));
        }
        section
    }

    fn start_memory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = MemoryForm {
            project: field("项目名称", window, cx),
            module: field("模块名称", window, cx),
            summary: field("简短结论", window, cx),
            evidence: field("可复核的证据或出处", window, cx),
        };
        self.edit(Edit::Memory(form), window, cx);
    }

    fn memory_form(&self, form: &MemoryForm, cx: &Context<Self>) -> impl IntoElement {
        v_flex()
            .w_full()
            .p_3()
            .gap_2()
            .bg(cx.theme().muted.alpha(0.45))
            .rounded(px(10.))
            .child(detail(
                format!("为 {} 录入 · 保存时自动核实", self.person.name),
                cx,
            ))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.input("project", &form.project)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.input("module", &form.module)),
                    ),
            )
            .child(self.input("summary", &form.summary))
            .child(self.input("evidence", &form.evidence))
            .child(
                h_flex()
                    .justify_end()
                    .gap_1()
                    .child(self.cancel_button(cx))
                    .child(self.button(
                        "save-memory",
                        "保存记忆",
                        Tone::Solid,
                        cx,
                        Self::save_memory,
                    )),
            )
    }

    fn save_memory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Edit::Memory(form)) = &self.edit else {
            return;
        };
        let action = Action::Remember {
            project: text(&form.project, cx),
            module: text(&form.module, cx),
            summary: text(&form.summary, cx),
            evidence: text(&form.evidence, cx),
        };
        self.query = Query::default();
        self.search
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.request(action, cx);
    }

    fn record(&self, m: &Memory, cx: &Context<Self>) -> impl IntoElement {
        let comparing = matches!(&self.confirmation,Some(Confirmation::Replace {old,selected:Some(_),..}) if *old==m.id);
        let mut card = v_flex()
            .w_full()
            .p_3()
            .gap(px(7.))
            .rounded(px(10.))
            .border_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(detail(
                        format!("#{} · {}  {}", m.id, m.name, age(m.created_at)),
                        cx,
                    ))
                    .child(status_badge(
                        state(m),
                        match m.status.as_str() {
                            "verified" if !m.archived => cx.theme().success,
                            "pending" if !m.archived => cx.theme().warning,
                            "disabled" => cx.theme().muted_foreground,
                            _ => cx.theme().muted_foreground,
                        },
                        cx,
                    )),
            )
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("{} / {}", m.project, m.module)),
            )
            .when(!comparing, |card| {
                card.child(
                    div()
                        .id(("memory-summary", m.id as usize))
                        .w_full()
                        .child(
                            TextView::markdown(
                                ElementId::named_usize("memory-summary-md", m.id as usize),
                                m.summary.clone(),
                            )
                            .selectable(true)
                            .scrollable(false)
                            .w_full()
                            .text_size(px(13.))
                            .text_color(cx.theme().foreground),
                        )
                        .test_support(),
                )
            });
        if self.query.all || m.employee_id != self.person.id {
            return card;
        }
        if !comparing {
            card = card.child(
                div()
                    .id(("memory-proof", m.id as usize))
                    .w_full()
                    .child(
                        v_flex()
                            .w_full()
                            .gap(px(2.))
                            .child(detail("证据", cx))
                            .child(
                                TextView::markdown(
                                    ElementId::named_usize("memory-proof-md", m.id as usize),
                                    m.evidence.clone(),
                                )
                                .selectable(true)
                                .scrollable(false)
                                .w_full()
                                .text_size(px(12.))
                                .text_color(cx.theme().muted_foreground),
                            ),
                    )
                    .test_support(),
            );
        }
        if self.edit.is_none() {
            if let Some(confirm) = &self.confirmation
                && confirm.id() == m.id
            {
                card = card.child(self.confirm_area(m, confirm, cx));
            } else {
                card = card.child(self.record_actions(m, cx));
            }
        }
        card
    }

    fn record_actions(&self, m: &Memory, cx: &Context<Self>) -> impl IntoElement {
        let id = m.id;
        let project = m.project.clone();
        let mut row = div().flex().flex_wrap().gap_1();
        if !m.archived && m.status == "pending" {
            row = row.child(self.button(
                ("verify", id as usize),
                "核实",
                Tone::Soft,
                cx,
                move |d, _, cx| d.request(Action::Verify(id), cx),
            ));
        }
        if !m.archived && m.status == "verified" {
            let scope = (m.project.clone(), m.module.clone());
            row = row.child(self.button(
                ("replace", id as usize),
                "选择替代记录",
                Tone::Soft,
                cx,
                move |d, _, cx| {
                    d.request(
                        Action::Choices {
                            old: id,
                            project: scope.0.clone(),
                            module: scope.1.clone(),
                        },
                        cx,
                    )
                },
            ));
            row = row.child(self.button(
                ("disable", id as usize),
                "停用",
                Tone::Plain,
                cx,
                move |d, _, cx| d.request(Action::Disable(id), cx),
            ));
        }
        if m.status == "disabled" {
            row = row.child(self.button(
                ("enable", id as usize),
                "启用",
                Tone::Soft,
                cx,
                move |d, _, cx| d.request(Action::Enable(id), cx),
            ));
        }
        if m.archived {
            row = row.child(self.button(
                ("restore", id as usize),
                "恢复整个项目",
                Tone::Soft,
                cx,
                move |d, _, cx| d.confirm(Confirmation::Restore(id, project.clone()), cx),
            ));
        } else {
            row = row.child(self.button(
                ("archive", id as usize),
                "归档项目",
                Tone::Plain,
                cx,
                move |d, _, cx| d.confirm(Confirmation::Archive(id, project.clone()), cx),
            ));
        }
        row.child(self.button(
            ("forget", id as usize),
            "删除",
            Tone::Danger,
            cx,
            move |d, _, cx| d.confirm(Confirmation::Forget(id), cx),
        ))
    }

    fn confirm(&mut self, confirmation: Confirmation, cx: &mut Context<Self>) {
        self.confirmation = Some(confirmation);
        self.notice = None;
        cx.notify();
    }
}

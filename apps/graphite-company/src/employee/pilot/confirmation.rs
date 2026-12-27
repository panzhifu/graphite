use super::{
    Action, Confirmation, Drawer, Memory,
    controls::{Tone, detail, divider},
};
use gpui_kit::{
    Context, ElementId, FontWeight, Window,
    component::{ActiveTheme, h_flex, text::TextView, v_flex},
    div,
    prelude::*,
    px,
};

impl Drawer {
    pub(super) fn confirm_area(
        &self,
        record: &Memory,
        confirmation: &Confirmation,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let mut body = v_flex().w_full().gap_2().child(divider(cx));
        let mut back = false;
        let mut tone = Tone::Danger;
        let (prompt, label) = match confirmation {
            Confirmation::Forget(id) => (
                format!("永久删除记忆 #{id}？这条记录无法恢复。"),
                "确认删除",
            ),
            Confirmation::Archive(_, project) => (
                format!(
                    "归档「{project}」的全部记忆？这会暂停该项目所有员工的记忆召回，包括当前搜索结果以外的记录。"
                ),
                "确认归档",
            ),
            Confirmation::Restore(_, project) => {
                tone = Tone::Solid;
                (
                    format!(
                        "恢复「{project}」下所有员工的项目记忆？只有有效且已核实的记录会重新参与召回。"
                    ),
                    "确认恢复",
                )
            }
            Confirmation::Replace {
                old,
                choices,
                selected,
            } => {
                if record.status != "verified" || record.archived {
                    return body
                        .child(detail("这条记忆已不可替代，请刷新结果。", cx))
                        .child(self.cancel_button(cx));
                }
                let Some(new) = choices.iter().find(|m| Some(m.id) == *selected) else {
                    let caption = if choices.is_empty() {
                        "本人在此项目和模块没有其他有效的已核实记忆。"
                    } else {
                        "请选择同一项目和模块里能纠正原结论的已核实记忆。"
                    };
                    return body
                        .child(detail(caption, cx))
                        .children(choices.iter().map(|m| self.choice(m, cx)))
                        .child(h_flex().justify_end().child(self.cancel_button(cx)));
                };
                back = true;
                body = body
                    .child(self.conclusion("原结论", record, cx))
                    .child(self.conclusion("替代结论", new, cx));
                (
                    format!("确认用 #{} 取代 #{old}？原结论将失效。", new.id),
                    "确认取代",
                )
            }
        };
        body.child(
            div()
                .text_color(if matches!(tone, Tone::Danger) {
                    cx.theme().danger
                } else {
                    cx.theme().foreground
                })
                .child(prompt),
        )
        .child(
            h_flex()
                .justify_end()
                .gap_1()
                .when(back, |row| {
                    row.child(self.button(
                        "choose-again",
                        "重新选择",
                        Tone::Soft,
                        cx,
                        |d, _, c| d.select(None, c),
                    ))
                })
                .child(self.cancel_button(cx))
                .child(self.button("confirm-memory", label, tone, cx, Self::commit)),
        )
    }

    fn conclusion(&self, label: &str, m: &Memory, cx: &Context<Self>) -> impl IntoElement {
        v_flex()
            .w_full()
            .gap_1()
            .rounded(px(8.))
            .p_2()
            .bg(cx.theme().muted.alpha(0.55))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("{label} · #{}", m.id)),
            )
            .child(
                TextView::markdown(
                    ElementId::named_usize("memory-conclusion-summary", m.id as usize),
                    m.summary.clone(),
                )
                .selectable(true)
                .scrollable(false)
                .w_full()
                .text_size(px(13.))
                .text_color(cx.theme().foreground),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap(px(2.))
                    .child(detail("证据", cx))
                    .child(
                        TextView::markdown(
                            ElementId::named_usize("memory-conclusion-proof", m.id as usize),
                            m.evidence.clone(),
                        )
                        .selectable(true)
                        .scrollable(false)
                        .w_full()
                        .text_size(px(12.))
                        .text_color(cx.theme().muted_foreground),
                    ),
            )
    }

    fn choice(&self, m: &Memory, cx: &Context<Self>) -> impl IntoElement {
        let id = m.id;
        v_flex()
            .w_full()
            .gap_1()
            .child(self.conclusion("候选结论", m, cx))
            .child(h_flex().justify_end().child(self.button(
                ("choose-replacement", id as usize),
                format!("选择 #{id}"),
                Tone::Soft,
                cx,
                move |d, _, c| d.select(Some(id), c),
            )))
    }

    fn select(&mut self, id: Option<i64>, cx: &mut Context<Self>) {
        if let Some(Confirmation::Replace { selected, .. }) = &mut self.confirmation {
            *selected = id;
            cx.notify();
        }
    }

    fn commit(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(confirm) = self.confirmation.take() else {
            return;
        };
        let action = match confirm {
            Confirmation::Forget(id) => Action::Forget(id),
            Confirmation::Archive(_, project) => Action::Archive(project),
            Confirmation::Restore(_, project) => Action::Restore(project),
            Confirmation::Replace {
                old,
                choices,
                selected: Some(new),
            } if choices.iter().any(|m| m.id == new) => Action::Replace(old, new),
            Confirmation::Replace { .. } => return,
        };
        self.request(action, cx);
    }
}

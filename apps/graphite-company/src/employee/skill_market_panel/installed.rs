//! Installed skills tab rendering.

use super::*;
use gpui_kit::{
    AnyElement, Context, ElementId, FontWeight, IntoElement, ParentElement, Styled,
    component::{ActiveTheme, h_flex, v_flex},
    div,
    prelude::*,
    px,
};
use pg_canvas_ui::scroll::floating_scrollbar;

impl SkillMarketPanel {
    pub(super) fn render_installed(&self, data: &MarketData, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let selected = self.selected.clone().or_else(|| {
            data.installed
                .first()
                .map(|skill| Selection::Installed(skill.skill_id.clone()))
        });
        let mut list = v_flex().w_full().gap_1().p_2();
        if data.installed.is_empty() {
            list = list.child(
                div()
                    .p_2()
                    .text_size(px(12.))
                    .text_color(theme.muted_foreground)
                    .child("尚未安装任何技能。"),
            );
        }
        for (index, skill) in data.installed.iter().enumerate() {
            let selection = Selection::Installed(skill.skill_id.clone());
            let active = selected.as_ref() == Some(&selection);
            let item = v_flex()
                .id(ElementId::named_usize("skill-installed-item", index))
                .w_full()
                .gap_1()
                .rounded(px(7.))
                .px_2()
                .py_1()
                .cursor_pointer()
                .when(active, |item| {
                    item.bg(theme.primary.alpha(0.14)).text_color(theme.primary)
                })
                .when(!active, |item| item.hover(|style| style.bg(theme.muted)))
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .child(skill.title.clone()),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .rounded(px(4.))
                                .px(px(4.))
                                .text_size(px(10.))
                                .bg(if skill.enabled {
                                    theme.primary.alpha(0.12)
                                } else {
                                    theme.muted
                                })
                                .child(if skill.enabled {
                                    "已启用"
                                } else {
                                    "已停用"
                                }),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.muted_foreground)
                        .truncate()
                        .child(format!(
                            "{}{}{}",
                            skill.skill_id,
                            if skill.global { " · 全局" } else { "" },
                            if skill.always_load { " · 常驻" } else { "" }
                        )),
                )
                .on_click(cx.listener(move |panel, _, _, cx| {
                    panel.selected = Some(selection.clone());
                    panel.detail_scroll.set_offset(Default::default());
                    cx.notify();
                }));
            list = list.child(item);
        }
        let list_view = v_flex()
            .relative()
            .w(px(200.))
            .h_full()
            .flex_shrink_0()
            .border_r_1()
            .border_color(theme.border)
            .bg(theme.muted.alpha(0.12))
            .child(
                div()
                    .id("skill-installed-list")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.list_scroll)
                    .child(list),
            )
            .child(floating_scrollbar(&self.list_scroll, cx));
        let detail = match selected.as_ref().and_then(|selection| match selection {
            Selection::Installed(skill_id) => data
                .installed
                .iter()
                .find(|skill| &skill.skill_id == skill_id),
            Selection::Market { .. } => None,
        }) {
            Some(skill) => {
                let id = skill.skill_id.clone();
                let enable = !skill.enabled;
                let toggle_id = id.clone();
                let global_id = id.clone();
                let always_id = id.clone();
                let update_id = id.clone();
                let force_id = id.clone();
                let uninstall_id = id.clone();
                let global = skill.global;
                let always_load = skill.always_load;
                let actions = h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(self.action_button(
                        format!("installed-toggle-{}", skill.skill_id),
                        if enable { "启用" } else { "停用" },
                        cx,
                        move |panel, cx| {
                            let id = toggle_id.clone();
                            panel.execute(cx, move |root| {
                                skill_bundle::set_skill_enabled(root, &id, enable)?;
                                Ok(format!(
                                    "已{}技能 {id}",
                                    if enable { "启用" } else { "停用" }
                                ))
                            });
                        },
                    ))
                    .child(self.action_button(
                        format!("installed-global-{}", skill.skill_id),
                        if global {
                            "取消全局"
                        } else {
                            "设为全局"
                        },
                        cx,
                        move |panel, cx| {
                            let id = global_id.clone();
                            panel.execute(cx, move |root| {
                                skill_bundle::set_skill_global(root, &id, !global)?;
                                Ok(format!(
                                    "已{}全局技能 {id}",
                                    if global { "取消" } else { "设为" }
                                ))
                            });
                        },
                    ))
                    .child(self.action_button(
                        format!("installed-always-{}", skill.skill_id),
                        if always_load {
                            "取消常驻"
                        } else {
                            "设为常驻"
                        },
                        cx,
                        move |panel, cx| {
                            let id = always_id.clone();
                            panel.execute(cx, move |root| {
                                skill_bundle::set_skill_always_load(root, &id, !always_load)?;
                                Ok(format!(
                                    "已{}常驻技能 {id}",
                                    if always_load { "取消" } else { "设为" }
                                ))
                            });
                        },
                    ))
                    .child(self.action_button(
                        format!("installed-update-{}", skill.skill_id),
                        "更新",
                        cx,
                        move |panel, cx| {
                            let id = update_id.clone();
                            panel.execute(cx, move |root| {
                                let outcome = skill_market::update_skill(root, &id, false)?;
                                Ok(if outcome.up_to_date {
                                    format!("技能 {id} 已是最新")
                                } else {
                                    format!("已更新技能 {id}")
                                })
                            });
                        },
                    ))
                    .child(self.action_button(
                        format!("installed-force-update-{}", skill.skill_id),
                        "强制更新",
                        cx,
                        move |panel, cx| {
                            let id = force_id.clone();
                            panel.execute(cx, move |root| {
                                let outcome = skill_market::update_skill(root, &id, true)?;
                                Ok(if outcome.up_to_date {
                                    format!("技能 {id} 已是最新")
                                } else {
                                    format!("已强制更新技能 {id}")
                                })
                            });
                        },
                    ))
                    .child(self.action_button(
                        format!("installed-uninstall-{}", skill.skill_id),
                        "卸载",
                        cx,
                        move |panel, cx| {
                            let id = uninstall_id.clone();
                            panel.execute(cx, move |root| {
                                skill_bundle::uninstall_skill(root, &id)?;
                                Ok(format!("已卸载技能 {id}"))
                            });
                        },
                    ));
                let detail = v_flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .h_full()
                    .gap_3()
                    .p_4()
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(skill.title.clone()),
                    )
                    .child(self.detail_row("技能编号", skill.skill_id.clone(), cx))
                    .child(self.detail_row(
                        "版本",
                        if skill.version.is_empty() {
                            "（未标注）".into()
                        } else {
                            skill.version.clone()
                        },
                        cx,
                    ))
                    .child(self.detail_row(
                        "说明",
                        if skill.description.is_empty() {
                            "（无）".into()
                        } else {
                            skill.description.clone()
                        },
                        cx,
                    ))
                    .child(
                        self.detail_row(
                            "来源",
                            format!(
                                "{} {}",
                                if skill.source_kind.is_empty() {
                                    "local"
                                } else {
                                    skill.source_kind.as_str()
                                },
                                skill.source_uri
                            )
                            .trim()
                            .to_owned(),
                            cx,
                        ),
                    )
                    .child(self.detail_row(
                        "状态",
                        if skill.enabled {
                            "已启用".into()
                        } else {
                            "已停用".into()
                        },
                        cx,
                    ))
                    .child(self.detail_row(
                        "作用范围",
                        if skill.global {
                            "全局（所有在职员工）".into()
                        } else {
                            "仅已分配员工".into()
                        },
                        cx,
                    ))
                    .child(self.detail_row(
                        "注入方式",
                        if skill.always_load {
                            "常驻（每轮注入完整正文）".into()
                        } else {
                            "按需加载（摘要目录）".into()
                        },
                        cx,
                    ))
                    .child(self.detail_row(
                        "本地修改",
                        if skill.locally_modified
                            || (!skill.source_uri.is_empty() && skill.checksum.is_empty())
                        {
                            "是（更新前需确认覆盖）".into()
                        } else {
                            "否".into()
                        },
                        cx,
                    ))
                    .child(self.detail_row("资源数量", skill.resource_count.to_string(), cx))
                    .child(actions);
                detail.into_any_element()
            }
            None => h_flex()
                .flex_1()
                .size_full()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .text_color(theme.muted_foreground)
                .child("从左侧选择一个已安装技能查看详情")
                .into_any_element(),
        };
        h_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(list_view)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .h_full()
                    .child(
                        div()
                            .id("skill-installed-detail")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.detail_scroll)
                            .child(detail),
                    )
                    .child(floating_scrollbar(&self.detail_scroll, cx)),
            )
            .into_any_element()
    }
}

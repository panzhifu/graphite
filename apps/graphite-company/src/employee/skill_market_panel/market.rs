//! Market tab rendering.

use super::*;
use gpui_kit::{
    AnyElement, Context, ElementId, FontWeight, IntoElement, ParentElement, Styled,
    component::{ActiveTheme, h_flex, input::Input, v_flex},
    div,
    prelude::*,
    px,
};
use pg_canvas_ui::scroll::floating_scrollbar;

impl SkillMarketPanel {
    pub(super) fn render_market(&self, data: &MarketData, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let selected = self.selected.clone().or_else(|| {
            data.result.skills.first().map(|skill| Selection::Market {
                source_id: skill.source_id.clone(),
                skill_id: skill.skill_id.clone(),
                path: skill.path.clone(),
            })
        });
        let mut list = v_flex().w_full().gap_1().p_2();
        if data.result.skills.is_empty() {
            list = list.child(
                div()
                    .p_2()
                    .text_size(px(12.))
                    .text_color(theme.muted_foreground)
                    .child("市场里没有匹配的技能。可调整搜索词或添加技能源后点同步。"),
            );
        }
        for (index, skill) in data.result.skills.iter().enumerate() {
            let selection = Selection::Market {
                source_id: skill.source_id.clone(),
                skill_id: skill.skill_id.clone(),
                path: skill.path.clone(),
            };
            let active = selected.as_ref() == Some(&selection);
            let item = v_flex()
                .id(ElementId::named_usize("skill-market-item", index))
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
                                .bg(if skill.installed {
                                    theme.primary.alpha(0.12)
                                } else {
                                    theme.muted
                                })
                                .child(if skill.installed {
                                    "已安装"
                                } else {
                                    "可安装"
                                }),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.muted_foreground)
                        .truncate()
                        .child(format!("{} · {}", skill.skill_id, skill.source_id)),
                )
                .on_click(cx.listener(move |panel, _, _, cx| {
                    panel.selected = Some(selection.clone());
                    panel.detail_scroll.set_offset(Default::default());
                    cx.notify();
                }));
            list = list.child(item);
        }
        if !data.result.pending_sources.is_empty() {
            list = list.child(
                div()
                    .p_2()
                    .text_size(px(11.))
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "尚未同步的源：{}（点击「同步全部」）",
                        data.result.pending_sources.join("、")
                    )),
            );
        }
        if !data.result.warnings.is_empty() {
            list = list.child(
                div()
                    .p_2()
                    .text_size(px(11.))
                    .text_color(theme.warning)
                    .child(data.result.warnings.join("；")),
            );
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
                    .id("skill-market-list")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.list_scroll)
                    .child(list),
            )
            .child(floating_scrollbar(&self.list_scroll, cx));

        let detail = match selected.as_ref().and_then(|selection| match selection {
            Selection::Market {
                source_id,
                skill_id,
                path,
            } => data.result.skills.iter().find(|skill| {
                &skill.source_id == source_id && &skill.skill_id == skill_id && &skill.path == path
            }),
            Selection::Installed(_) => None,
        }) {
            Some(skill) => {
                let installed = data
                    .installed
                    .iter()
                    .find(|item| item.skill_id == skill.skill_id);
                let source_id = skill.source_id.clone();
                let skill_id = skill.skill_id.clone();
                let path = skill.path.clone();
                let mut actions = h_flex().gap_2().flex_wrap();
                if skill.installed {
                    let update_id = skill_id.clone();
                    actions = actions.child(self.action_button(
                        format!("update-{}", skill_id),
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
                    ));
                    let force_id = skill_id.clone();
                    actions = actions.child(self.action_button(
                        format!("force-update-{}", skill_id),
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
                    ));
                    if let Some(installed) = installed {
                        let toggle_id = skill_id.clone();
                        let enable = !installed.enabled;
                        actions = actions.child(self.action_button(
                            format!("toggle-{}", skill_id),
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
                        ));
                    }
                    let uninstall_id = skill_id.clone();
                    actions = actions.child(self.action_button(
                        format!("uninstall-{}", skill_id),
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
                } else {
                    let install_source = source_id.clone();
                    let install_id = skill_id.clone();
                    let install_path = path.clone();
                    actions = actions.child(self.action_button(
                        format!("install-{}", skill_id),
                        "安装",
                        cx,
                        move |panel, cx| {
                            let source = install_source.clone();
                            let id = install_id.clone();
                            let path = install_path.clone();
                            panel.execute(cx, move |root| {
                                let outcome = skill_market::install_from_source(
                                    root,
                                    &source,
                                    &id,
                                    Some(&path),
                                )?;
                                Ok(format!(
                                    "已安装技能 {id}，资源 {} 个",
                                    outcome.resource_count
                                ))
                            });
                        },
                    ));
                }
                let mut detail = v_flex().flex_1().min_w_0().min_h_0().h_full().gap_3().p_4();
                detail = detail
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(skill.title.clone()),
                    )
                    .child(self.detail_row("技能编号", skill.skill_id.clone(), cx))
                    .child(self.detail_row("市场来源", skill.source_id.clone(), cx))
                    .child(self.detail_row(
                        "路径",
                        if skill.path.is_empty() {
                            "（根目录）".into()
                        } else {
                            skill.path.clone()
                        },
                        cx,
                    ))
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
                    .child(self.detail_row(
                        "状态",
                        if skill.installed {
                            "已安装".into()
                        } else {
                            "未安装".into()
                        },
                        cx,
                    ));
                if let Some(installed) = installed {
                    detail = detail.child(self.detail_row(
                        "本地修改",
                        if installed.locally_modified
                            || (!installed.source_uri.is_empty() && installed.checksum.is_empty())
                        {
                            "是（更新前需确认覆盖）".into()
                        } else {
                            "否".into()
                        },
                        cx,
                    ));
                }
                detail = detail.child(actions);
                detail.into_any_element()
            }
            None => h_flex()
                .flex_1()
                .size_full()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .text_color(theme.muted_foreground)
                .child("从左侧选择一个技能查看详情")
                .into_any_element(),
        };
        let body = h_flex().flex_1().min_h_0().w_full().child(list_view).child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .h_full()
                .child(
                    div()
                        .id("skill-market-detail")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.detail_scroll)
                        .child(detail),
                )
                .child(floating_scrollbar(&self.detail_scroll, cx)),
        );

        let query_input = Input::new(&self.query);
        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .p_3()
                    .items_center()
                    .child(div().flex_1().min_w_0().child(query_input))
                    .child(self.action_button("search", "搜索", cx, |panel, cx| {
                        panel.reload(cx);
                    })),
            )
            .child(self.render_sources(data, cx))
            .child(body)
            .into_any_element()
    }
}

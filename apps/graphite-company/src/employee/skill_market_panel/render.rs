//! Rendering helpers for the skill market panel.

use super::*;
use gpui_kit::{
    AnyElement, Context, ElementId, FontWeight, IntoElement, ParentElement, Render, SharedString,
    Styled, TestSupportExt, Window,
    assets::IconName,
    component::{ActiveTheme, Icon, h_flex, input::Input, v_flex},
    div,
    prelude::*,
    px,
};

impl SkillMarketPanel {
    pub(super) fn action_button(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        cx: &Context<Self>,
        click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        div()
            .id(ElementId::Name(
                format!("skill-market-{}", id.into()).into(),
            ))
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .h(px(27.))
            .px(px(9.))
            .rounded(px(6.))
            .text_size(px(12.))
            .cursor_pointer()
            .text_color(cx.theme().muted_foreground)
            .hover(|style| style.bg(cx.theme().muted))
            .child(label.into())
            .on_click(cx.listener(move |this, _, _, cx| click(this, cx)))
            .test_support()
    }

    pub(super) fn tab_button(
        &self,
        tab: MarketTab,
        label: &'static str,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let active = self.tab == tab;
        div()
            .id(ElementId::Name(format!("skill-market-tab-{label}").into()))
            .rounded(px(6.))
            .px(px(9.))
            .py(px(4.))
            .text_size(px(12.))
            .cursor_pointer()
            .when(active, |element| {
                element
                    .bg(theme.primary.alpha(0.14))
                    .text_color(theme.primary)
            })
            .when(!active, |element| {
                element.hover(|style| style.bg(theme.muted))
            })
            .child(label)
            .on_click(cx.listener(move |panel, _, _, cx| {
                panel.tab = tab;
                panel.list_scroll.set_offset(Default::default());
                panel.detail_scroll.set_offset(Default::default());
                if let Some(Ok(data)) = panel.data.as_ref() {
                    panel.selected = match tab {
                        MarketTab::Market => {
                            data.result.skills.first().map(|skill| Selection::Market {
                                source_id: skill.source_id.clone(),
                                skill_id: skill.skill_id.clone(),
                                path: skill.path.clone(),
                            })
                        }
                        MarketTab::Installed => data
                            .installed
                            .first()
                            .map(|skill| Selection::Installed(skill.skill_id.clone())),
                    };
                }
                cx.notify();
            }))
    }

    pub(super) fn render_sources(&self, data: &MarketData, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let mut sources = v_flex().w_full().gap_1();
        for source in &data.sources {
            let source_id = match source {
                SkillSource::Local { id, .. }
                | SkillSource::GitHub { id, .. }
                | SkillSource::Registry { id, .. } => id.clone(),
            };
            let remove_id = source_id.clone();
            sources = sources.child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_center()
                    .text_size(px(11.))
                    .text_color(theme.muted_foreground)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(source_label(source)),
                    )
                    .child(self.action_button(
                        format!("remove-source-{source_id}"),
                        "移除",
                        cx,
                        move |panel, cx| {
                            let id = remove_id.clone();
                            panel.execute(cx, move |root| {
                                skill_market::remove_source(root, &id)?;
                                Ok(format!("已移除技能源 {id}"))
                            });
                        },
                    )),
            );
        }
        let sync_all = self.action_button("sync-all", "同步全部", cx, |panel, cx| {
            panel.execute(cx, |root| {
                let reports = skill_market::sync_source(root, None)?;
                let count: usize = reports.iter().map(|report| report.skill_count).sum();
                Ok(format!(
                    "已同步 {} 个技能源，共 {count} 个技能",
                    reports.len()
                ))
            });
        });
        let add_local = self.action_button("add-local", "添加本地", cx, |panel, cx| {
            let id = panel.source_id.read(cx).value().trim().to_owned();
            let target = panel.source_target.read(cx).value().trim().to_owned();
            if id.is_empty() || target.is_empty() {
                panel.set_message(true, "请填写 source_id 与本地路径", cx);
                return;
            }
            let id_owned = id.clone();
            panel.execute(cx, move |root| {
                skill_market::add_source(
                    root,
                    SkillSource::Local {
                        id: id_owned.clone(),
                        path: target.clone(),
                    },
                )?;
                Ok(format!("已添加本地源 {id_owned}"))
            });
        });
        let add_github = self.action_button("add-github", "添加 GitHub", cx, |panel, cx| {
            let id = panel.source_id.read(cx).value().trim().to_owned();
            let repo = panel.source_target.read(cx).value().trim().to_owned();
            if id.is_empty() || repo.is_empty() {
                panel.set_message(true, "请填写 source_id 与仓库 owner/repo", cx);
                return;
            }
            let id_owned = id.clone();
            panel.execute(cx, move |root| {
                skill_market::add_source(
                    root,
                    SkillSource::GitHub {
                        id: id_owned.clone(),
                        repo: repo.clone(),
                        branch: String::new(),
                        path: String::new(),
                    },
                )?;
                Ok(format!("已添加 GitHub 源 {id_owned}"))
            });
        });
        v_flex()
            .w_full()
            .gap_1()
            .p_3()
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("技能源"),
                    )
                    .child(sync_all),
            )
            .child(sources)
            .child(
                v_flex()
                    .w_full()
                    .gap_1()
                    .mt_1()
                    .child(Input::new(&self.source_id))
                    .child(Input::new(&self.source_target))
                    .child(h_flex().gap_2().child(add_local).child(add_github)),
            )
            .into_any_element()
    }

    pub(super) fn detail_row(
        &self,
        label: &'static str,
        value: String,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        h_flex()
            .w_full()
            .items_start()
            .gap_2()
            .child(
                div()
                    .w(px(72.))
                    .flex_shrink_0()
                    .text_size(px(12.))
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            )
            .child(div().flex_1().min_w_0().text_size(px(12.)).child(value))
    }
}

impl Render for SkillMarketPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let header = h_flex()
            .w_full()
            .h(px(64.))
            .flex_shrink_0()
            .px(px(22.))
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .child(Icon::new(IconName::Star).size(px(18.)))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("技能市场"),
            )
            .child(div().flex_1())
            .child(self.action_button("refresh", "刷新", cx, |panel, cx| panel.reload(cx)))
            .child(self.action_button("close", "关闭", cx, |panel, cx| panel.close(cx)));
        let tabs = h_flex()
            .gap_1()
            .px(px(12.))
            .pt(px(8.))
            .child(self.tab_button(MarketTab::Market, "市场", cx))
            .child(self.tab_button(MarketTab::Installed, "已安装", cx))
            .when(self.loading, |row| {
                row.child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.muted_foreground)
                        .child("加载中…"),
                )
            })
            .when(self.submitting, |row| {
                row.child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.muted_foreground)
                        .child("处理中…"),
                )
            });
        let message = self.message.as_ref().map(|(error, message)| {
            div()
                .px(px(12.))
                .py(px(4.))
                .text_size(px(11.))
                .text_color(if *error { theme.danger } else { theme.primary })
                .child(message.clone())
        });
        let body = match &self.data {
            None => h_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .text_color(theme.muted_foreground)
                .child("正在读取技能市场…")
                .into_any_element(),
            Some(Err(error)) => h_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .p_4()
                .text_size(px(12.))
                .text_color(theme.danger)
                .child(format!("读取技能市场失败 · {error}"))
                .into_any_element(),
            Some(Ok(data)) => match self.tab {
                MarketTab::Market => self.render_market(data, cx),
                MarketTab::Installed => self.render_installed(data, cx),
            },
        };
        v_flex()
            .id("skill-market-panel")
            .size_full()
            .track_focus(&self.focus)
            .child(header)
            .child(tabs)
            .when_some(message, |column, message| column.child(message))
            .child(body)
    }
}

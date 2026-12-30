//! Left navigation rail for the company workbench.

use super::EmployeeView;
use gpui_kit::{
    Context,
    assets::IconName,
    component::{ActiveTheme, Icon, v_flex},
    div,
    prelude::*,
    px,
};

impl EmployeeView {
    pub(super) fn navigation(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let asset_active = self.asset_panel.is_some();
        let document_canvas = self
            .document_panel
            .as_ref()
            .map(|panel| panel.read(cx).canvas());
        let document_active =
            document_canvas == Some(crate::employee::document_panel::DocumentCanvas::Documents);
        let skill_active = document_canvas
            == Some(crate::employee::document_panel::DocumentCanvas::Skills)
            || self.skill_market_panel.is_some();
        let employee_active = self.panel.is_none()
            && self.task_panel.is_none()
            && !document_active
            && !skill_active
            && !asset_active
            && self.plugin_panel.is_none()
            && self.skill_market_panel.is_none()
            && self.project_canvas.is_none();
        let project_active = self.project_canvas.is_some();
        let task_active = self.task_panel.is_some();
        let plugin_active = self.plugin_panel.is_some();
        v_flex()
            .id("sidebar-navigation")
            .w(px(super::RAIL))
            .flex_shrink_0()
            .h_full()
            .items_center()
            .pt(px(16.))
            .bg(theme.muted.alpha(0.32))
            .border_r_1()
            .border_color(theme.border)
            .child(
                v_flex()
                    .id("employees")
                    .size(px(56.))
                    .rounded(px(12.))
                    .items_center()
                    .justify_center()
                    .gap(px(3.))
                    .when(employee_active, |item| {
                        item.bg(theme.primary.alpha(0.11)).text_color(theme.primary)
                    })
                    .when(!employee_active, |item| {
                        item.cursor_pointer().hover(|style| style.bg(theme.muted))
                    })
                    .child(Icon::new(IconName::UsersRound).size(px(20.)))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child("员工"),
                    )
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.focus.focus(window, cx);
                        view.overview(cx);
                    })),
            )
            .child(
                v_flex()
                    .id("projects")
                    .mt(px(8.))
                    .size(px(56.))
                    .rounded(px(12.))
                    .items_center()
                    .justify_center()
                    .gap(px(3.))
                    .when(project_active, |item| {
                        item.bg(theme.primary.alpha(0.11)).text_color(theme.primary)
                    })
                    .when(!project_active, |item| {
                        item.cursor_pointer().hover(|style| style.bg(theme.muted))
                    })
                    .child(Icon::new(IconName::FolderKanban).size(px(20.)))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child("项目"),
                    )
                    .on_click(cx.listener(|view, _, window, cx| {
                        if view.project_canvas.is_some() {
                            return;
                        }
                        view.focus.focus(window, cx);
                        view.open_projects_canvas(window, cx);
                    })),
            )
            .child(
                v_flex()
                    .id("tasks")
                    .mt(px(8.))
                    .size(px(56.))
                    .rounded(px(12.))
                    .items_center()
                    .justify_center()
                    .gap(px(3.))
                    .when(task_active, |item| {
                        item.bg(theme.primary.alpha(0.11)).text_color(theme.primary)
                    })
                    .when(!task_active, |item| {
                        item.cursor_pointer().hover(|style| style.bg(theme.muted))
                    })
                    .child(Icon::new(IconName::ListTree).size(px(20.)))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child("任务"),
                    )
                    .on_click(cx.listener(|view, _, window, cx| {
                        if view.task_panel.is_some() {
                            return;
                        }
                        view.focus.focus(window, cx);
                        view.open_tasks_panel(window, cx);
                    })),
            )
            .child(
                v_flex()
                    .id("documents")
                    .mt(px(8.))
                    .size(px(56.))
                    .rounded(px(12.))
                    .items_center()
                    .justify_center()
                    .gap(px(3.))
                    .when(document_active, |item| {
                        item.bg(theme.primary.alpha(0.11)).text_color(theme.primary)
                    })
                    .when(!document_active, |item| {
                        item.cursor_pointer().hover(|style| style.bg(theme.muted))
                    })
                    .child(Icon::new(IconName::FileText).size(px(20.)))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child("文档"),
                    )
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.focus.focus(window, cx);
                        view.open_documents_panel(window, cx);
                    })),
            )
            .child(
                v_flex()
                    .id("skills")
                    .mt(px(8.))
                    .size(px(56.))
                    .rounded(px(12.))
                    .items_center()
                    .justify_center()
                    .gap(px(3.))
                    .when(skill_active, |item| {
                        item.bg(theme.primary.alpha(0.11)).text_color(theme.primary)
                    })
                    .when(!skill_active, |item| {
                        item.cursor_pointer().hover(|style| style.bg(theme.muted))
                    })
                    .child(Icon::new(IconName::Star).size(px(20.)))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child("技能"),
                    )
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.focus.focus(window, cx);
                        view.open_skills_panel(window, cx);
                    })),
            )
            .child(
                v_flex()
                    .id("assets")
                    .mt(px(8.))
                    .size(px(56.))
                    .rounded(px(12.))
                    .items_center()
                    .justify_center()
                    .gap(px(3.))
                    .when(asset_active, |item| {
                        item.bg(theme.primary.alpha(0.11)).text_color(theme.primary)
                    })
                    .when(!asset_active, |item| {
                        item.cursor_pointer().hover(|style| style.bg(theme.muted))
                    })
                    .child(Icon::new(IconName::Database).size(px(20.)))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child("资产"),
                    )
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.focus.focus(window, cx);
                        view.open_assets_panel(window, cx);
                    })),
            )
            .child(
                v_flex()
                    .id("plugins")
                    .mt(px(8.))
                    .size(px(56.))
                    .rounded(px(12.))
                    .items_center()
                    .justify_center()
                    .gap(px(3.))
                    .when(plugin_active, |item| {
                        item.bg(theme.primary.alpha(0.11)).text_color(theme.primary)
                    })
                    .when(!plugin_active, |item| {
                        item.cursor_pointer().hover(|style| style.bg(theme.muted))
                    })
                    .child(Icon::new(IconName::Blocks).size(px(20.)))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child("插件"),
                    )
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.focus.focus(window, cx);
                        view.open_plugin_panels(window, cx);
                    })),
            )
            .child(div().flex_1())
            .child(
                v_flex()
                    .id("settings")
                    .size(px(56.))
                    .rounded(px(12.))
                    .items_center()
                    .justify_center()
                    .gap(px(3.))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.muted))
                    .child(Icon::new(IconName::Settings).size(px(20.)))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child("设置"),
                    )
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.focus.focus(window, cx);
                        view.open_settings(window, cx);
                    })),
            )
            .pb(px(14.))
    }
}

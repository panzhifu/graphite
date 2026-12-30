use super::*;
use gpui_kit::{
    Context, FontWeight, IntoElement, Render, Window,
    assets::IconName,
    component::{ActiveTheme, Icon, h_flex, v_flex},
    div,
    prelude::*,
    px,
};
use pg_canvas_ui::scroll::floating_scrollbar;

mod card;
mod controls;

pub(super) fn priority_color(
    priority: Priority,
    theme: &gpui_kit::component::Theme,
) -> gpui_kit::Hsla {
    match priority {
        Priority::Urgent => theme.danger,
        Priority::High => theme.warning,
        Priority::Normal => theme.primary,
        Priority::Low => theme.muted_foreground,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ButtonKind {
    Primary,
    Secondary,
    Ghost,
    GhostDanger,
    Danger,
}

#[derive(Clone, Copy)]
struct ButtonStyle {
    kind: ButtonKind,
    icon: Option<gpui_kit::assets::IconName>,
    compact: bool,
}

impl ButtonStyle {
    fn new(kind: ButtonKind) -> Self {
        Self {
            kind,
            icon: None,
            compact: false,
        }
    }

    fn icon(mut self, icon: gpui_kit::assets::IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    fn compact(mut self) -> Self {
        self.compact = true;
        self
    }
}
impl Render for ProjectCanvas {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let projects = self
            .projects
            .as_ref()
            .and_then(|result| result.as_ref().ok());
        let active_count = projects
            .map(|projects| projects.iter().filter(|p| p.status != "archived").count())
            .unwrap_or(0);
        let archived_count = projects
            .map(|projects| projects.iter().filter(|p| p.status == "archived").count())
            .unwrap_or(0);
        let total_count = projects.map(Vec::len).unwrap_or(0);
        let header = h_flex()
            .w_full()
            .flex_shrink_0()
            .px(px(24.))
            .py(px(14.))
            .gap(px(12.))
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.background)
            .child(
                div()
                    .size(px(38.))
                    .rounded(px(11.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(theme.primary.alpha(0.12))
                    .border_1()
                    .border_color(theme.primary.alpha(0.18))
                    .child(Icon::new(IconName::FolderKanban).size(px(19.)).text_color(theme.primary)),
            )
            .child(
                v_flex()
                    .gap(px(2.))
                    .min_w_0()
                    .flex_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_size(px(17.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("项目节点"),
                            )
                            .when(self.busy || self.loading, |row| {
                                row.child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(theme.muted_foreground)
                                        .child("同步中…"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(format!(
                                "{active_count} 个进行中 · {archived_count} 个已归档 · 打开节点查看 Git Diff"
                            )),
                    ),
            )
            .child(self.action_button(
                "project-refresh",
                "刷新",
                ButtonStyle::new(ButtonKind::Ghost).icon(IconName::RefreshCw),
                cx,
                |canvas, _, cx| canvas.reload(cx),
            ))
            .child(self.action_button(
                "project-new",
                "新建项目",
                ButtonStyle::new(ButtonKind::Primary).icon(IconName::Plus),
                cx,
                |canvas, window, cx| canvas.begin_create(window, cx),
            ));
        let mut content = v_flex().w_full().max_w(px(1280.)).gap(px(14.));
        if let Some(feedback) = &self.feedback {
            let ok = feedback.is_ok();
            let message = match feedback {
                Ok(message) | Err(message) => message.clone(),
            };
            content = content.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .px(px(12.))
                    .py(px(9.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if ok {
                        theme.success.alpha(0.35)
                    } else {
                        theme.danger.alpha(0.35)
                    })
                    .bg(if ok {
                        theme.success.alpha(0.1)
                    } else {
                        theme.danger.alpha(0.1)
                    })
                    .child(
                        Icon::new(if ok {
                            IconName::CircleCheck
                        } else {
                            IconName::CircleAlert
                        })
                        .size(px(14.))
                        .text_color(if ok {
                            theme.success
                        } else {
                            theme.danger
                        }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.))
                            .text_color(if ok { theme.success } else { theme.danger })
                            .child(message),
                    ),
            );
        }
        match &self.projects {
            None => {
                content = content.child(
                    v_flex()
                        .w_full()
                        .items_center()
                        .gap(px(10.))
                        .py(px(54.))
                        .child(
                            div()
                                .size(px(42.))
                                .rounded(px(12.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(theme.primary.alpha(0.1))
                                .child(
                                    Icon::new(IconName::FolderSearch)
                                        .size(px(20.))
                                        .text_color(theme.primary),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(theme.muted_foreground)
                                .child("正在读取项目节点…"),
                        ),
                );
            }
            Some(Err(error)) => {
                content = content.child(
                    v_flex()
                        .w_full()
                        .items_center()
                        .gap(px(10.))
                        .py(px(48.))
                        .px(px(24.))
                        .rounded(px(16.))
                        .border_1()
                        .border_color(theme.danger.alpha(0.3))
                        .bg(theme.danger.alpha(0.06))
                        .child(
                            div()
                                .size(px(42.))
                                .rounded(px(12.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(theme.danger.alpha(0.12))
                                .child(
                                    Icon::new(IconName::CircleAlert)
                                        .size(px(20.))
                                        .text_color(theme.danger),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.danger)
                                .child("读取项目节点失败"),
                        )
                        .child(
                            div()
                                .max_w(px(520.))
                                .text_center()
                                .text_size(px(11.5))
                                .text_color(theme.muted_foreground)
                                .child(error.clone()),
                        )
                        .child(div().mt(px(2.)).child(self.action_button(
                            "project-error-refresh",
                            "重试",
                            ButtonStyle::new(ButtonKind::Secondary).icon(IconName::RefreshCw),
                            cx,
                            |canvas, _, cx| canvas.reload(cx),
                        ))),
                );
            }
            Some(Ok(all_projects)) if all_projects.is_empty() => {
                content = content.child(self.empty_state(&theme, cx));
            }
            Some(Ok(all_projects)) => {
                let mut visible: Vec<&Project> = all_projects
                    .iter()
                    .filter(|project| {
                        self.filter.matches(&project.status)
                            && self
                                .priority_filter
                                .is_none_or(|priority| project.priority == priority)
                    })
                    .collect();
                sort_projects(&mut visible);
                let mut priority_row = h_flex().w_full().flex_wrap().gap_1();
                for priority in
                    std::iter::once(None).chain(Priority::ALL.into_iter().rev().map(Some))
                {
                    priority_row = priority_row.child(self.priority_filter_chip(priority, cx));
                }
                let toolbar = h_flex()
                    .w_full()
                    .flex_wrap()
                    .items_start()
                    .justify_between()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(
                                h_flex()
                                    .w_full()
                                    .flex_wrap()
                                    .gap_1()
                                    .child(self.filter_chip(ProjectFilter::All, total_count, cx))
                                    .child(self.filter_chip(
                                        ProjectFilter::Active,
                                        active_count,
                                        cx,
                                    ))
                                    .child(self.filter_chip(
                                        ProjectFilter::Archived,
                                        archived_count,
                                        cx,
                                    )),
                            )
                            .child(priority_row),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(5.))
                            .text_size(px(11.))
                            .whitespace_nowrap()
                            .text_color(theme.muted_foreground)
                            .child(Icon::new(IconName::GitBranch).size(px(12.)))
                            .child("点击卡片打开 Git Diff"),
                    );
                content = content.child(toolbar);
                if visible.is_empty() {
                    content = content.child(self.filtered_empty(&theme, cx));
                } else {
                    let mut grid = h_flex().w_full().flex_wrap().items_start().gap(px(14.));
                    for (index, project) in visible.into_iter().enumerate() {
                        grid = grid.child(self.project_card(index, project, &theme, cx));
                    }
                    content = content.child(grid);
                }
            }
        }
        let root = v_flex()
            .relative()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        div()
                            .id("project-canvas-body")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(
                                v_flex()
                                    .w_full()
                                    .items_center()
                                    .px(px(24.))
                                    .py(px(18.))
                                    .gap(px(14.))
                                    .child(content),
                            ),
                    )
                    .child(floating_scrollbar(&self.scroll, cx)),
            );
        if let Some(form) = &self.form {
            root.child(self.form_overlay(form, &theme, cx))
        } else {
            root
        }
    }
}

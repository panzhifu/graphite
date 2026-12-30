use super::super::*;
use super::{ButtonKind, ButtonStyle, priority_color};
use gpui_kit::{
    Context, ElementId, FontWeight, IntoElement, TestSupportExt as _, Window,
    assets::IconName,
    component::{ActiveTheme, Icon, h_flex, input::Input, v_flex},
    div,
    prelude::*,
    px,
};

impl ProjectCanvas {
    pub(super) fn action_button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<gpui_kit::SharedString>,
        style: ButtonStyle,
        cx: &Context<Self>,
        click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let ButtonStyle {
            kind,
            icon,
            compact,
        } = style;
        let height = if compact { px(26.) } else { px(32.) };
        let padding = if compact { px(8.) } else { px(12.) };
        let font_size = if compact { px(11.) } else { px(12.) };
        let (text_color, background, border, hover_bg, hover_text) = match kind {
            ButtonKind::Primary => (
                theme.primary_foreground,
                Some(theme.primary),
                theme.primary,
                theme.primary_hover,
                theme.primary_foreground,
            ),
            ButtonKind::Secondary => (
                theme.foreground,
                Some(theme.secondary),
                theme.border,
                theme.secondary_hover,
                theme.foreground,
            ),
            ButtonKind::Ghost => (
                theme.muted_foreground,
                None,
                theme.transparent,
                theme.muted,
                theme.foreground,
            ),
            ButtonKind::GhostDanger => (
                theme.muted_foreground,
                None,
                theme.transparent,
                theme.danger.alpha(0.12),
                theme.danger,
            ),
            ButtonKind::Danger => (
                theme.danger_foreground,
                Some(theme.danger),
                theme.danger,
                theme.danger_hover,
                theme.danger_foreground,
            ),
        };
        let mut button = div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .gap(px(5.))
            .h(height)
            .px(padding)
            .rounded(px(if compact { 6. } else { 8. }))
            .border_1()
            .border_color(border)
            .text_size(font_size)
            .font_weight(if kind == ButtonKind::Primary {
                FontWeight::MEDIUM
            } else {
                FontWeight::NORMAL
            })
            .cursor_pointer()
            .text_color(text_color)
            .when_some(background, |el, bg| el.bg(bg))
            .when(self.busy || self.loading, |el| el.opacity(0.65))
            .hover(move |style| style.bg(hover_bg).text_color(hover_text));
        if let Some(icon) = icon {
            button = button.child(Icon::new(icon).size(px(if compact { 12. } else { 14. })));
        }
        button
            .child(label.into())
            .on_click(cx.listener(move |this, _, window, cx| {
                if !this.busy {
                    this.focus.focus(window, cx);
                    click(this, window, cx);
                }
            }))
            .test_support()
    }

    pub(super) fn filter_chip(
        &self,
        filter: ProjectFilter,
        count: usize,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let active = self.filter == filter;
        div()
            .id(("project-filter", filter as usize))
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(30.))
            .px(px(11.))
            .rounded(px(8.))
            .border_1()
            .border_color(if active {
                theme.primary.alpha(0.35)
            } else {
                theme.transparent
            })
            .bg(if active {
                theme.primary.alpha(0.12)
            } else {
                theme.secondary.alpha(0.25)
            })
            .text_size(px(12.))
            .whitespace_nowrap()
            .flex_shrink_0()
            .text_color(if active {
                theme.primary
            } else {
                theme.muted_foreground
            })
            .cursor_pointer()
            .hover(move |style| {
                style.bg(if active {
                    theme.primary.alpha(0.16)
                } else {
                    theme.muted
                })
            })
            .child(filter.label())
            .child(
                div()
                    .px(px(5.))
                    .py(px(1.))
                    .rounded(px(5.))
                    .text_size(px(10.))
                    .bg(if active {
                        theme.primary.alpha(0.16)
                    } else {
                        theme.muted.alpha(0.6)
                    })
                    .child(format!("{count}")),
            )
            .on_click(cx.listener(move |canvas, _, window, cx| {
                canvas.focus.focus(window, cx);
                canvas.filter = filter;
                canvas.scroll.set_offset(Default::default());
                cx.notify();
            }))
            .test_support()
    }

    pub(super) fn priority_filter_chip(
        &self,
        priority: Option<Priority>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let active = self.priority_filter == priority;
        let tone = priority.map_or(theme.primary, |priority| priority_color(priority, theme));
        let id = priority.map_or("all", Priority::as_str);
        div()
            .id(ElementId::Name(
                format!("project-priority-filter-{id}").into(),
            ))
            .flex()
            .items_center()
            .justify_center()
            .h(px(26.))
            .px(px(9.))
            .rounded(px(7.))
            .text_size(px(11.))
            .whitespace_nowrap()
            .flex_shrink_0()
            .cursor_pointer()
            .border_1()
            .border_color(if active {
                tone.alpha(0.32)
            } else {
                theme.transparent
            })
            .when(active, |chip| chip.bg(tone.alpha(0.12)).text_color(tone))
            .when(!active, |chip| {
                chip.text_color(theme.muted_foreground)
                    .hover(move |style| style.bg(theme.muted))
            })
            .child(match priority {
                Some(priority) => priority.label(),
                None => "全部优先级",
            })
            .on_click(cx.listener(move |canvas, _, window, cx| {
                canvas.focus.focus(window, cx);
                canvas.priority_filter = priority;
                canvas.scroll.set_offset(Default::default());
                cx.notify();
            }))
            .test_support()
    }

    pub(super) fn form_priority_chip(
        &self,
        priority: Priority,
        active: bool,
        theme: &gpui_kit::component::Theme,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let tone = priority_color(priority, theme);
        div()
            .id(ElementId::Name(
                format!("project-form-priority-{}", priority.as_str()).into(),
            ))
            .flex()
            .items_center()
            .justify_center()
            .h(px(28.))
            .px(px(11.))
            .rounded(px(7.))
            .border_1()
            .border_color(if active {
                tone.alpha(0.4)
            } else {
                theme.border
            })
            .bg(if active {
                tone.alpha(0.14)
            } else {
                theme.secondary.alpha(0.3)
            })
            .text_size(px(11.5))
            .whitespace_nowrap()
            .flex_shrink_0()
            .text_color(if active { tone } else { theme.muted_foreground })
            .cursor_pointer()
            .hover(move |style| style.bg(theme.muted))
            .child(priority.label())
            .on_click(cx.listener(move |canvas, _, _, cx| {
                if canvas.busy {
                    return;
                }
                if let Some(form) = &mut canvas.form {
                    form.priority = priority;
                }
                cx.notify();
            }))
            .test_support()
    }

    pub(super) fn field(
        &self,
        label: &'static str,
        hint: Option<&'static str>,
        theme: &gpui_kit::component::Theme,
        control: impl IntoElement,
    ) -> impl IntoElement {
        v_flex()
            .w_full()
            .gap(px(6.))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child(label),
                    )
                    .when_some(hint, |row, hint| {
                        row.child(
                            div()
                                .text_size(px(10.5))
                                .text_color(theme.muted_foreground)
                                .child(hint),
                        )
                    }),
            )
            .child(control)
    }

    pub(super) fn form_overlay(
        &self,
        form: &Form,
        theme: &gpui_kit::component::Theme,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        v_flex()
            .absolute()
            .inset_0()
            .occlude()
            .items_center()
            .justify_center()
            .px(px(24.))
            .py(px(24.))
            .bg(gpui_kit::black().alpha(0.4))
            .child(self.form_view(form, theme, cx))
    }

    pub(super) fn form_view(
        &self,
        form: &Form,
        theme: &gpui_kit::component::Theme,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let (title, subtitle) = match &form.mode {
            FormMode::Create => (
                "新建项目节点",
                "关联本地仓库或项目目录；选择文件夹会自动填写项目名称",
            ),
            FormMode::Edit(_) => ("编辑项目节点", "修改项目元数据不会移动磁盘上的真实目录"),
        };
        let directory_field = self.field(
            "项目目录",
            Some("真实目录绝对路径"),
            theme,
            h_flex()
                .w_full()
                .gap_2()
                .items_center()
                .child(div().flex_1().min_w_0().child(Input::new(&form.root)))
                .child(self.action_button(
                    "project-browse",
                    "浏览",
                    ButtonStyle::new(ButtonKind::Secondary).icon(IconName::FolderOpen),
                    cx,
                    |canvas, window, cx| canvas.browse(window, cx),
                )),
        );
        let mut body = v_flex()
            .w_full()
            .max_w(px(720.))
            .rounded(px(16.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .shadow_lg()
            .overflow_hidden()
            .child(
                h_flex()
                    .w_full()
                    .gap(px(10.))
                    .items_center()
                    .px(px(18.))
                    .py(px(14.))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .size(px(34.))
                            .rounded(px(10.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(theme.primary.alpha(0.12))
                            .child(
                                Icon::new(IconName::FolderPlus)
                                    .size(px(17.))
                                    .text_color(theme.primary),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap(px(2.))
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(theme.muted_foreground)
                                    .child(subtitle),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap(px(16.))
                    .p(px(18.))
                    .child(self.field(
                        "项目名称",
                        Some("留空则使用文件夹名称"),
                        theme,
                        div().w_full().child(Input::new(&form.name)),
                    ))
                    .child(directory_field),
            );
        let mut priority_row = h_flex().w_full().flex_wrap().gap_1();
        for priority in Priority::ALL {
            priority_row = priority_row.child(self.form_priority_chip(
                priority,
                form.priority == priority,
                theme,
                cx,
            ));
        }
        body = body.child(div().w_full().px(px(18.)).pb(px(16.)).child(self.field(
            "优先级",
            Some("高和紧急会优先排列"),
            theme,
            priority_row,
        )));
        body = body.child(div().px(px(18.)).pb(px(16.)).child(self.field(
            "默认基线分支",
            Some("Git 仓库留空自动识别当前分支；普通目录忽略"),
            theme,
            div().w_full().child(Input::new(&form.branch)),
        )));
        body = body.child(div().w_full().px(px(18.)).pb(px(16.)).child(self.field(
            "项目说明",
            Some("可选"),
            theme,
            div().w_full().child(Input::new(&form.description)),
        )));
        if let Some(Err(message)) = &self.feedback {
            body = body.child(
                div().w_full().px(px(18.)).pb(px(16.)).child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap_2()
                        .px(px(12.))
                        .py(px(9.))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(theme.danger.alpha(0.35))
                        .bg(theme.danger.alpha(0.1))
                        .child(
                            Icon::new(IconName::CircleAlert)
                                .size(px(14.))
                                .text_color(theme.danger),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(12.))
                                .text_color(theme.danger)
                                .child(message.clone()),
                        ),
                ),
            );
        }
        body.child(self.form_footer(theme, cx))
    }

    pub(super) fn form_footer(
        &self,
        theme: &gpui_kit::component::Theme,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        h_flex()
            .w_full()
            .justify_end()
            .gap_2()
            .px(px(18.))
            .py(px(13.))
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.background.alpha(0.6))
            .child(self.action_button(
                "project-cancel",
                "取消",
                ButtonStyle::new(ButtonKind::Ghost),
                cx,
                |canvas, _, cx| {
                    canvas.form = None;
                    canvas.feedback = None;
                    cx.notify();
                },
            ))
            .child(self.action_button(
                "project-save",
                "保存节点",
                ButtonStyle::new(ButtonKind::Primary).icon(IconName::Check),
                cx,
                |canvas, _, cx| canvas.save(cx),
            ))
    }

    pub(super) fn empty_state(
        &self,
        theme: &gpui_kit::component::Theme,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        v_flex()
            .w_full()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .py(px(54.))
            .px(px(24.))
            .rounded(px(16.))
            .border_1()
            .border_dashed()
            .border_color(theme.border)
            .bg(theme.secondary.alpha(0.18))
            .child(
                div()
                    .size(px(46.))
                    .rounded(px(14.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(theme.primary.alpha(0.12))
                    .child(Icon::new(IconName::FolderPlus).size(px(22.)).text_color(theme.primary)),
            )
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("还没有项目节点"),
            )
            .child(
                div()
                    .max_w(px(420.))
                    .text_center()
                    .text_size(px(12.))
                    .text_color(theme.muted_foreground)
                    .child("把一个真实仓库或项目目录登记为节点，之后可以查看 Git Diff，并与任务 worktree 关联。"),
            )
            .child(
                div().mt(px(4.)).child(self.action_button(
    "project-empty-create",
    "新建第一个项目",
    ButtonStyle::new(ButtonKind::Primary).icon(IconName::Plus),
    cx,
    |canvas, window, cx| canvas.begin_create(window, cx),
)),
            )
    }

    pub(super) fn filtered_empty(
        &self,
        theme: &gpui_kit::component::Theme,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        v_flex()
            .w_full()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .py(px(44.))
            .child(
                div()
                    .size(px(42.))
                    .rounded(px(12.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(theme.muted.alpha(0.35))
                    .child(
                        Icon::new(IconName::FolderSearch)
                            .size(px(20.))
                            .text_color(theme.muted_foreground),
                    ),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .child("当前筛选下没有项目节点"),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.muted_foreground)
                    .child("切换筛选条件，或新建一个项目节点。"),
            )
            .child(div().mt(px(4.)).child(self.action_button(
                "project-clear-filter",
                "查看全部",
                ButtonStyle::new(ButtonKind::Secondary),
                cx,
                |canvas, _, cx| {
                    canvas.filter = ProjectFilter::All;
                    cx.notify();
                },
            )))
    }
}

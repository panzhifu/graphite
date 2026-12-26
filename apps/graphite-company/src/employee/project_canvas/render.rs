use super::*;
use gpui_kit::{
    Context, ElementId, FontWeight, IntoElement, Render, TestSupportExt as _, Window,
    assets::IconName,
    component::{ActiveTheme, Icon, h_flex, input::Input, v_flex},
    div,
    prelude::*,
    px,
};
use pg_canvas_ui::scroll::floating_scrollbar;

impl ProjectCanvas {
    fn button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<gpui_kit::SharedString>,
        cx: &Context<Self>,
        click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .h(px(29.))
            .px(px(10.))
            .rounded(px(7.))
            .text_size(px(12.))
            .cursor_pointer()
            .text_color(theme.muted_foreground)
            .hover(|style| style.bg(theme.muted))
            .child(label.into())
            .on_click(cx.listener(move |this, _, window, cx| {
                if !this.busy {
                    this.focus.focus(window, cx);
                    click(this, window, cx);
                }
            }))
            .test_support()
    }

    fn form_view(
        &self,
        form: &Form,
        theme: &gpui_kit::component::Theme,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let title = match &form.mode {
            FormMode::Create => "新建项目节点",
            FormMode::Edit(_) => "编辑项目节点",
        };
        let kind_chip =
            |kind: &'static str, label: &'static str, form: &Form, cx: &Context<Self>| {
                let active = form.kind == kind;
                div()
                    .id((
                        "project-kind",
                        match kind {
                            "git_repo" => 0_usize,
                            "graphite_project" => 1,
                            _ => 2,
                        },
                    ))
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .text_size(px(11.))
                    .cursor_pointer()
                    .when(active, |d| {
                        d.bg(theme.primary).text_color(theme.primary_foreground)
                    })
                    .when(!active, |d| {
                        d.bg(theme.muted).text_color(theme.muted_foreground)
                    })
                    .child(label)
                    .on_click(cx.listener(move |canvas, _, _, cx| {
                        if let Some(form) = &mut canvas.form {
                            form.kind = kind.to_owned();
                        }
                        cx.notify();
                    }))
            };
        let mut body = v_flex()
            .w_full()
            .max_w(px(620.))
            .gap_3()
            .p_4()
            .rounded(px(12.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .shadow_sm()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child("节点类型"),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .child(kind_chip("git_repo", "Git 仓库", form, cx))
                            .child(kind_chip("graphite_project", "Graphite 项目", form, cx))
                            .child(kind_chip("folder", "普通目录", form, cx)),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child("项目名称"),
                    )
                    .child(Input::new(&form.name)),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child("项目目录"),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(div().flex_1().min_w_0().child(Input::new(&form.root)))
                            .child(self.button(
                                "project-browse",
                                "浏览…",
                                cx,
                                |canvas, window, cx| canvas.browse(window, cx),
                            )),
                    ),
            );
        if form.kind == "git_repo" {
            body = body.child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child("默认分支"),
                    )
                    .child(Input::new(&form.branch)),
            );
        }
        body = body.child(
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.muted_foreground)
                        .child("说明"),
                )
                .child(Input::new(&form.description)),
        );
        body.child(
            h_flex()
                .justify_end()
                .gap_2()
                .child(self.button("project-cancel", "取消", cx, |canvas, _, cx| {
                    canvas.form = None;
                    canvas.feedback = None;
                    cx.notify();
                }))
                .child(
                    self.button("project-save", "保存节点", cx, |canvas, _, cx| {
                        canvas.save(cx)
                    }),
                ),
        )
    }
}

impl Render for ProjectCanvas {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let header = h_flex()
            .w_full()
            .flex_shrink_0()
            .px(px(22.))
            .py(px(14.))
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .child(Icon::new(IconName::FolderKanban).size(px(18.)))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("项目节点画布"),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.muted_foreground)
                    .child(match &self.projects {
                        Some(Ok(projects)) => format!("{} 个项目节点", projects.len()),
                        _ => String::new(),
                    }),
            )
            .child(div().flex_1())
            .child(self.button(
                "project-new",
                "＋ 新建项目节点",
                cx,
                |canvas, window, cx| canvas.begin_create(window, cx),
            ))
            .child(self.button("project-refresh", "刷新", cx, |canvas, _, cx| {
                canvas.reload(cx)
            }));
        let mut body = v_flex()
            .id("project-canvas-body")
            .flex_1()
            .min_h_0()
            .w_full()
            .gap_3()
            .p(px(22.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll);
        if let Some(feedback) = &self.feedback {
            body = body.child(
                div()
                    .text_size(px(12.))
                    .text_color(match feedback {
                        Ok(_) => theme.success,
                        Err(_) => theme.danger,
                    })
                    .child(match feedback {
                        Ok(message) | Err(message) => message.clone(),
                    }),
            );
        }
        if let Some(form) = &self.form {
            body = body.child(self.form_view(form, theme, cx));
        }
        match &self.projects {
            None => {
                body = body.child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme.muted_foreground)
                        .child("正在读取项目节点…"),
                );
            }
            Some(Err(error)) => {
                body = body.child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme.danger)
                        .child(format!("读取项目节点失败 · {error}")),
                );
            }
            Some(Ok(projects)) if projects.is_empty() => {
                body = body.child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme.muted_foreground)
                        .child("暂无项目节点。点击「＋ 新建项目节点」选择一个真实仓库或项目目录，保存后会作为节点显示在画布中。"),
                );
            }
            Some(Ok(projects)) => {
                let mut grid = h_flex().w_full().flex_wrap().items_start().gap_3();
                for (index, project) in projects.iter().enumerate() {
                    let open = project.clone();
                    let edit_project = project.clone();
                    let archive_id = project.project_id.clone();
                    let delete_id = project.project_id.clone();
                    let archived = project.status == "archived";
                    let card_id = ElementId::named_usize("project-node", index);
                    let mut card = v_flex()
                        .id(card_id)
                        .w(px(276.))
                        .flex_shrink_0()
                        .gap_2()
                        .p_3()
                        .rounded(px(12.))
                        .border_1()
                        .border_color(if archived {
                            theme.border
                        } else {
                            theme.primary.alpha(0.35)
                        })
                        .bg(if archived {
                            theme.muted.alpha(0.22)
                        } else {
                            theme.background
                        })
                        .shadow_sm();
                    let info = v_flex()
                        .id(("project-open", index))
                        .w_full()
                        .gap_1()
                        .cursor_pointer()
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(theme.muted_foreground)
                                        .child(project.project_id.clone()),
                                )
                                .child(div().flex_1())
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(if archived {
                                            theme.muted_foreground
                                        } else {
                                            theme.success
                                        })
                                        .child(status_label(&project.status)),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(project.name.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme.muted_foreground)
                                .child(format!(
                                    "{} · {}",
                                    kind_label(&project.kind),
                                    if project.kind == "git_repo"
                                        && !project.default_branch.is_empty()
                                    {
                                        format!("分支 {}", project.default_branch)
                                    } else {
                                        project.root_path.clone()
                                    }
                                )),
                        )
                        .when(project.kind == "git_repo", |info| {
                            info.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(theme.muted_foreground)
                                    .child(project.root_path.clone()),
                            )
                        })
                        .when(!project.description.is_empty(), |info| {
                            info.child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(theme.muted_foreground)
                                    .child(project.description.clone()),
                            )
                        })
                        .on_click(cx.listener(move |canvas, _, _, cx| {
                            canvas.open_project(&open, cx);
                        }));
                    card = card.child(info);
                    let mut actions = h_flex().gap_1();
                    actions = actions.child(self.button(
                        ("project-edit", index),
                        "编辑",
                        cx,
                        move |canvas, window, cx| canvas.begin_edit(&edit_project, window, cx),
                    ));
                    actions = actions.child(self.button(
                        ("project-archive", index),
                        if archived { "恢复" } else { "归档" },
                        cx,
                        move |canvas, _, cx| {
                            canvas.run(
                                Some(Save::Archive {
                                    id: archive_id.clone(),
                                    archived: !archived,
                                }),
                                cx,
                            )
                        },
                    ));
                    if self.confirm_delete.as_deref() == Some(project.project_id.as_str()) {
                        actions = actions.child(self.button(
                            ("project-delete-confirm", index),
                            "确认删除",
                            cx,
                            move |canvas, _, cx| {
                                let id = delete_id.clone();
                                canvas.run(Some(Save::Delete { id }), cx)
                            },
                        ));
                    } else {
                        let delete_id = delete_id.clone();
                        actions = actions.child(self.button(
                            ("project-delete", index),
                            "删除",
                            cx,
                            move |canvas, _, cx| {
                                canvas.confirm_delete = Some(delete_id.clone());
                                cx.notify();
                            },
                        ));
                    }
                    card = card.child(actions);
                    grid = grid.child(card);
                }
                body = body.child(grid);
            }
        }
        v_flex()
            .size_full()
            .bg(theme.background)
            .child(header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(body)
                    .child(floating_scrollbar(&self.scroll, cx)),
            )
    }
}

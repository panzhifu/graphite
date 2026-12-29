use super::super::*;
use super::{ButtonKind, ButtonStyle};
use gpui_kit::{
    Context, ElementId, FontWeight, IntoElement,
    assets::IconName,
    component::{Icon, h_flex, v_flex},
    div,
    prelude::*,
    px,
};
use pg_employee::directory::compat::Project;

impl ProjectCanvas {
    pub(super) fn project_card(
        &self,
        index: usize,
        project: &Project,
        theme: &gpui_kit::component::Theme,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let open = project.clone();
        let edit_project = project.clone();
        let archive_id = project.project_id.clone();
        let delete_id = project.project_id.clone();
        let archived = project.status == "archived";
        let priority = project.priority;
        let priority_tone = super::priority_color(priority, theme);
        let card_id = ElementId::named_usize("project-node", index);
        let hover_border = if archived {
            theme.border
        } else {
            theme.primary.alpha(0.42)
        };
        let card_bg = if archived {
            theme.muted.alpha(0.12)
        } else {
            theme.secondary.alpha(0.32)
        };
        let hover_bg = if archived {
            theme.muted.alpha(0.2)
        } else {
            theme.secondary.alpha(0.5)
        };
        let mut card = v_flex()
            .id(card_id)
            .w(px(304.))
            .h(px(248.))
            .flex_shrink_0()
            .gap(px(10.))
            .p(px(13.))
            .rounded(px(14.))
            .border_1()
            .border_color(theme.border)
            .bg(card_bg)
            .shadow_sm()
            .cursor_pointer()
            .hover(move |style| style.bg(hover_bg).border_color(hover_border));
        let info = v_flex()
            .id(("project-open", index))
            .w_full()
            .flex_1()
            .min_h_0()
            .gap(px(8.))
            .cursor_pointer()
            .child(
                h_flex()
                    .w_full()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(9.))
                    .child(
                        div()
                            .size(px(30.))
                            .flex_shrink_0()
                            .rounded(px(9.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(if archived {
                                theme.muted.alpha(0.45)
                            } else {
                                theme.primary.alpha(0.12)
                            })
                            .child(Icon::new(IconName::FolderKanban).size(px(15.)).text_color(
                                if archived {
                                    theme.muted_foreground
                                } else {
                                    theme.primary
                                },
                            )),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(theme.muted_foreground)
                                    .child("项目"),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme.muted_foreground.alpha(0.8))
                                    .font_family(theme.mono_font_family.clone())
                                    .child(project.project_id.clone()),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .px(px(7.))
                            .py(px(3.))
                            .rounded(px(999.))
                            .bg(priority_tone.alpha(0.12))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(priority_tone)
                                    .child(priority.label()),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(4.))
                            .px(px(7.))
                            .py(px(3.))
                            .rounded(px(999.))
                            .bg(if archived {
                                theme.muted.alpha(0.45)
                            } else {
                                theme.success.alpha(0.12)
                            })
                            .child(div().size(px(5.)).rounded_full().bg(if archived {
                                theme.muted_foreground
                            } else {
                                theme.success
                            }))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(if archived {
                                        theme.muted_foreground
                                    } else {
                                        theme.success
                                    })
                                    .child(status_label(&project.status)),
                            ),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex_shrink_0()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if archived {
                        theme.muted_foreground
                    } else {
                        theme.foreground
                    })
                    .line_clamp(1)
                    .child(project.name.clone()),
            )
            .child(
                div()
                    .w_full()
                    .flex_shrink_0()
                    .min_h(px(32.))
                    .text_size(px(11.5))
                    .line_height(px(16.))
                    .text_color(theme.muted_foreground)
                    .line_clamp(2)
                    .when(project.description.trim().is_empty(), |desc| {
                        desc.child("暂无项目说明")
                    })
                    .when(!project.description.trim().is_empty(), |desc| {
                        desc.child(project.description.clone())
                    }),
            )
            .child(div().flex_1())
            .child(
                v_flex()
                    .w_full()
                    .flex_shrink_0()
                    .gap(px(4.))
                    .when(!project.default_branch.trim().is_empty(), |meta| {
                        meta.child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap(px(5.))
                                .text_size(px(10.5))
                                .text_color(theme.muted_foreground)
                                .child(
                                    Icon::new(IconName::GitBranch)
                                        .size(px(11.))
                                        .text_color(theme.primary),
                                )
                                .child(
                                    div()
                                        .font_family(theme.mono_font_family.clone())
                                        .truncate()
                                        .child(project.default_branch.clone()),
                                ),
                        )
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap(px(5.))
                            .text_size(px(10.5))
                            .text_color(theme.muted_foreground)
                            .child(
                                Icon::new(IconName::Folder)
                                    .size(px(11.))
                                    .text_color(theme.muted_foreground),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(theme.mono_font_family.clone())
                                    .child(project.root_path.clone()),
                            ),
                    ),
            )
            .on_click(cx.listener(move |canvas, _, _, cx| {
                canvas.open_project(&open, cx);
            }));
        card = card.child(info).child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .pt(px(8.))
                .border_t_1()
                .border_color(theme.border.alpha(0.6))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(10.5))
                        .text_color(theme.muted_foreground)
                        .truncate()
                        .child(if archived {
                            "已归档项目".to_owned()
                        } else {
                            "打开项目".to_owned()
                        }),
                )
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .gap(px(2.))
                        .child(
                            self.action_button(
                                ("project-edit", index),
                                "编辑",
                                ButtonStyle::new(ButtonKind::Ghost)
                                    .icon(IconName::Pencil)
                                    .compact(),
                                cx,
                                move |canvas, window, cx| {
                                    canvas.begin_edit(&edit_project, window, cx)
                                },
                            ),
                        )
                        .child(
                            self.action_button(
                                ("project-archive", index),
                                if archived { "恢复" } else { "归档" },
                                ButtonStyle::new(ButtonKind::Ghost)
                                    .icon(if archived {
                                        IconName::ArchiveRestore
                                    } else {
                                        IconName::Archive
                                    })
                                    .compact(),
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
                            ),
                        )
                        .when(
                            self.confirm_delete.as_deref() == Some(project.project_id.as_str()),
                            |row| {
                                row.child(
                                    self.action_button(
                                        ("project-delete-confirm", index),
                                        "确认删除",
                                        ButtonStyle::new(ButtonKind::Danger)
                                            .icon(IconName::Trash)
                                            .compact(),
                                        cx,
                                        {
                                            let delete_id = delete_id.clone();
                                            move |canvas, _, cx| {
                                                canvas.run(
                                                    Some(Save::Delete {
                                                        id: delete_id.clone(),
                                                    }),
                                                    cx,
                                                )
                                            }
                                        },
                                    ),
                                )
                            },
                        )
                        .when(
                            self.confirm_delete.as_deref() != Some(project.project_id.as_str()),
                            |row| {
                                let delete_id = delete_id.clone();
                                row.child(
                                    self.action_button(
                                        ("project-delete", index),
                                        "删除",
                                        ButtonStyle::new(ButtonKind::GhostDanger)
                                            .icon(IconName::Trash)
                                            .compact(),
                                        cx,
                                        move |canvas, _, cx| {
                                            canvas.confirm_delete = Some(delete_id.clone());
                                            cx.notify();
                                        },
                                    ),
                                )
                            },
                        ),
                ),
        );
        card
    }
}

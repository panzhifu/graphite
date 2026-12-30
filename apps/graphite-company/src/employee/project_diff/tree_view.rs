//! Project directory tree with quick file filtering.

use super::ProjectDiffPanel;
use crate::company_workbench::project_files;
use gpui_kit::{
    Context, ElementId, FontWeight, IntoElement,
    assets::IconName,
    component::{Icon, h_flex, input::Input, v_flex},
    div,
    prelude::*,
    px,
};
use pg_canvas_ui::scroll::floating_scrollbar;
use std::path::Path;

impl ProjectDiffPanel {
    pub(super) fn tree_sidebar(
        &self,
        theme: &gpui_kit::component::Theme,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let root_name = Path::new(&self.project.root_path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("项目")
            .to_owned();
        v_flex()
            .w(px(230.))
            .flex_shrink_0()
            .h_full()
            .min_h_0()
            .border_r_1()
            .border_color(theme.border)
            .child(
                v_flex()
                    .px_3()
                    .py_2()
                    .gap_1()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.muted_foreground)
                            .child("目录树 · 审阅"),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child(format!("{} · {}", self.project.project_id, root_name)),
                    )
                    .child(div().pt_1().child(Input::new(&self.tree_filter_input))),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        div()
                            .id("project-tree-files")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.tree_scroll)
                            .p_2()
                            .child(if self.tree_filter.is_empty() {
                                self.tree_directory("", 0, theme, cx)
                            } else {
                                self.filtered_tree(theme, cx)
                            }),
                    )
                    .child(floating_scrollbar(&self.tree_scroll, cx)),
            )
    }

    fn filtered_tree(
        &self,
        theme: &gpui_kit::component::Theme,
        cx: &Context<Self>,
    ) -> gpui_kit::AnyElement {
        let entries =
            project_files::search_files(&self.project.root_path, &self.tree_filter, 5, 200);
        let mut column = v_flex().w_full().gap_1();
        match entries {
            Err(error) => {
                column = column.child(
                    div()
                        .px_2()
                        .text_size(px(11.))
                        .text_color(theme.danger)
                        .child(error),
                );
            }
            Ok(entries) if entries.is_empty() => {
                column = column.child(
                    div()
                        .px_2()
                        .text_size(px(11.))
                        .text_color(theme.muted_foreground)
                        .child("没有匹配的文件"),
                );
            }
            Ok(entries) => {
                for entry in entries {
                    let selected = self.tree_selected.as_deref() == Some(entry.path.as_str());
                    let path = entry.path.clone();
                    let label = entry.path.clone();
                    let row = h_flex()
                        .id(ElementId::Name(
                            format!("project-tree-filter-{}", entry.path).into(),
                        ))
                        .w_full()
                        .items_center()
                        .gap(px(4.))
                        .px(px(6.))
                        .py(px(4.))
                        .rounded(px(5.))
                        .cursor_pointer()
                        .when(selected, |row| {
                            row.bg(theme.primary.alpha(0.14)).text_color(theme.primary)
                        })
                        .when(!selected, |row| row.hover(|style| style.bg(theme.muted)))
                        .child(
                            Icon::new(IconName::FileText)
                                .size(px(13.))
                                .text_color(theme.muted_foreground),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(11.))
                                .child(label),
                        )
                        .on_click(cx.listener(move |panel, _, window, cx| {
                            panel.open_file(&path, window, cx);
                        }));
                    column = column.child(row);
                }
            }
        }
        column.into_any_element()
    }

    pub(super) fn tree_directory(
        &self,
        base: &str,
        depth: usize,
        theme: &gpui_kit::component::Theme,
        cx: &Context<Self>,
    ) -> gpui_kit::AnyElement {
        let mut column = v_flex().w_full().gap_1();
        match self.tree_children.get(base) {
            None => {
                column = column.child(
                    div()
                        .pl(px(8. + depth as f32 * 14.))
                        .text_size(px(11.))
                        .text_color(theme.muted_foreground)
                        .child("正在读取…"),
                );
            }
            Some(Err(error)) => {
                column = column.child(
                    div()
                        .pl(px(8. + depth as f32 * 14.))
                        .text_size(px(11.))
                        .text_color(theme.danger)
                        .child(format!("读取失败 · {error}")),
                );
            }
            Some(Ok(entries)) => {
                for entry in entries {
                    let expanded = entry.is_dir && self.tree_expanded.contains(&entry.path);
                    let selected =
                        !entry.is_dir && self.tree_selected.as_deref() == Some(entry.path.as_str());
                    let path = entry.path.clone();
                    let is_dir = entry.is_dir;
                    let row = h_flex()
                        .id(ElementId::Name(
                            format!("project-tree-{}", entry.path).into(),
                        ))
                        .w_full()
                        .items_center()
                        .gap(px(4.))
                        .pl(px(6. + depth as f32 * 14.))
                        .pr_2()
                        .py(px(4.))
                        .rounded(px(5.))
                        .cursor_pointer()
                        .when(selected, |row| {
                            row.bg(theme.primary.alpha(0.14)).text_color(theme.primary)
                        })
                        .when(!selected, |row| row.hover(|style| style.bg(theme.muted)))
                        .when(entry.is_dir, |row| {
                            row.child(
                                Icon::new(if expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .size(px(12.))
                                .text_color(theme.muted_foreground),
                            )
                            .child(
                                Icon::new(if expanded {
                                    IconName::FolderOpen
                                } else {
                                    IconName::Folder
                                })
                                .size(px(13.))
                                .text_color(theme.primary.alpha(0.85)),
                            )
                        })
                        .when(!entry.is_dir, |row| {
                            row.child(
                                Icon::new(IconName::FileText)
                                    .size(px(13.))
                                    .text_color(theme.muted_foreground),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .child(entry.name.clone()),
                        )
                        .on_click(cx.listener(move |panel, _, window, cx| {
                            if is_dir {
                                panel.toggle_directory(&path, cx);
                            } else {
                                panel.open_file(&path, window, cx);
                            }
                        }));
                    column = column.child(row);
                    if expanded {
                        column =
                            column.child(self.tree_directory(&entry.path, depth + 1, theme, cx));
                    }
                }
            }
        }
        column.into_any_element()
    }
}

//! Read-only review view and lightweight edit mode for a selected project file.

use gpui_kit::assets::IconName;
use gpui_kit::{
    Context, ElementId, Focusable as _, FontWeight, IntoElement, Window,
    component::{
        h_flex,
        input::{Input, Textarea},
        text::TextView,
        v_flex,
    },
    div,
    prelude::*,
    px,
};
use pg_canvas_ui::scroll::floating_scrollbar;

use super::ProjectDiffPanel;

pub(super) fn is_markdown_path(path: &str) -> bool {
    std::path::Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("md")
                || extension.eq_ignore_ascii_case("markdown")
                || extension.eq_ignore_ascii_case("mdx")
        })
}

impl ProjectDiffPanel {
    pub(super) fn apply_file_find(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let content = editor.textarea.read(cx).value().to_string();
        let query = self.file_find.trim();
        if query.is_empty() {
            return;
        }
        let line_count = content.lines().count();
        if line_count == 0 {
            return;
        }
        let target = if let Ok(line) = query.parse::<usize>() {
            line.saturating_sub(1).min(line_count - 1)
        } else {
            let needle = query.to_lowercase();
            match content
                .lines()
                .position(|line| line.to_lowercase().contains(&needle))
            {
                Some(index) => index,
                None => return,
            }
        };
        self.review_scroll.scroll_to_item(target);
        cx.notify();
    }

    pub(super) fn toggle_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        if editor.editing && editor.dirty {
            self.editor_message = Some((false, "当前文件有未保存修改，请先保存或还原".into()));
            cx.notify();
            return;
        }
        editor.editing = !editor.editing;
        if editor.editing {
            editor.textarea.focus_handle(cx).focus(window, cx);
        } else {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn editor_pane(
        &self,
        theme: &gpui_kit::component::Theme,
        cx: &Context<Self>,
    ) -> gpui_kit::AnyElement {
        let Some(editor) = self.editor.as_ref() else {
            let mut pane = v_flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .items_center()
                .justify_center()
                .gap_2()
                .p_4();
            if let Some((_, message)) = &self.editor_message {
                pane = pane.child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme.danger)
                        .child(message.clone()),
                );
            } else {
                pane = v_flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme.muted_foreground)
                            .child("从左侧目录树选择文件进行查看与审阅"),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child("大范围修改交给 Agent 工具完成，人工仅做轻量编辑"),
                    );
            }
            return pane.into_any_element();
        };
        let content = editor.textarea.read(cx).value().to_string();
        let mut header = h_flex()
            .w_full()
            .px_3()
            .py_2()
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(editor.path.clone()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .rounded(px(4.))
                    .px(px(5.))
                    .py(px(1.))
                    .text_size(px(10.))
                    .bg(if editor.editing {
                        theme.primary.alpha(0.14)
                    } else {
                        theme.secondary.alpha(0.4)
                    })
                    .text_color(if editor.editing {
                        theme.primary
                    } else {
                        theme.muted_foreground
                    })
                    .child(if editor.editing {
                        "轻量编辑"
                    } else {
                        "审阅模式"
                    }),
            );
        if editor.dirty {
            header = header.child(
                div()
                    .flex_shrink_0()
                    .rounded(px(4.))
                    .px(px(5.))
                    .py(px(1.))
                    .text_size(px(10.))
                    .bg(theme.primary.alpha(0.14))
                    .text_color(theme.primary)
                    .child("未保存"),
            );
        }
        if editor.editing {
            header = header
                .child(self.window_button(
                    "project-editor-save",
                    IconName::Save,
                    "保存",
                    cx,
                    |panel, _, cx| panel.save_file(cx),
                ))
                .child(self.window_button(
                    "project-editor-restore",
                    IconName::RotateCcw,
                    "还原",
                    cx,
                    |panel, window, cx| panel.restore_file(window, cx),
                ))
                .child(self.window_button(
                    "project-editor-done",
                    IconName::Eye,
                    "完成审阅",
                    cx,
                    |panel, window, cx| panel.toggle_editing(window, cx),
                ));
        } else {
            header = header.child(self.window_button(
                "project-editor-edit",
                IconName::Pencil,
                "编辑",
                cx,
                |panel, window, cx| panel.toggle_editing(window, cx),
            ));
        }
        let mut pane = v_flex().flex_1().min_w_0().min_h_0().h_full().child(header);
        if let Some((ok, message)) = &self.editor_message {
            pane = pane.child(
                div()
                    .px_3()
                    .py_1()
                    .text_size(px(11.))
                    .text_color(if *ok { theme.success } else { theme.danger })
                    .child(message.clone()),
            );
        }
        if editor.editing {
            pane.child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(
                        Textarea::new(&editor.textarea)
                            .appearance(false)
                            .bordered(false)
                            .w_full()
                            .h_full()
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .font_family("monospace"),
                    ),
            )
            .into_any_element()
        } else if is_markdown_path(&editor.path) {
            let markdown = TextView::markdown(
                ElementId::Name(format!("project-file-markdown-{}", editor.path).into()),
                content,
            )
            .selectable(true)
            .scrollable(false)
            .w_full()
            .text_size(px(13.))
            .text_color(theme.foreground);
            pane.child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        div()
                            .id("project-file-markdown-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.review_scroll)
                            .p_3()
                            .child(markdown),
                    )
                    .child(floating_scrollbar(&self.review_scroll, cx)),
            )
            .into_any_element()
        } else {
            pane = pane.child(
                h_flex()
                    .w_full()
                    .px_3()
                    .py_1()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(div().flex_1().child(Input::new(&self.file_find_input))),
            );
            let mut lines_box = v_flex()
                .id("project-file-review-content")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_scroll()
                .track_scroll(&self.review_scroll)
                .p_2()
                .font_family("monospace")
                .text_size(px(12.));
            if content.is_empty() {
                lines_box =
                    lines_box.child(div().text_color(theme.muted_foreground).child("空文件"));
            } else {
                const MAX_REVIEW_LINES: usize = 4000;
                for (index, line) in content.lines().enumerate() {
                    if index >= MAX_REVIEW_LINES {
                        lines_box = lines_box.child(
                            div()
                                .pt_2()
                                .text_size(px(11.))
                                .text_color(theme.muted_foreground)
                                .child("文件行数较多，仅预览前 4000 行；使用 Diff 或 Agent 查看完整内容"),
                        );
                        break;
                    }
                    let trimmed = line.trim_start();
                    let color = if trimmed.starts_with("//")
                        || (trimmed.starts_with('#')
                            && !trimmed.starts_with("#[")
                            && !trimmed.starts_with("#!"))
                    {
                        theme.muted_foreground
                    } else if trimmed.starts_with("#[") || trimmed.starts_with("#!") {
                        theme.primary
                    } else {
                        theme.foreground
                    };
                    lines_box = lines_box.child(
                        h_flex()
                            .id(ElementId::named_usize("project-file-line", index))
                            .w_full()
                            .items_start()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(42.))
                                    .flex_shrink_0()
                                    .text_color(theme.muted_foreground.alpha(0.75))
                                    .child(format!("{:>4}", index + 1)),
                            )
                            .child(div().flex_1().min_w_0().text_color(color).child(
                                if line.is_empty() {
                                    " ".to_owned()
                                } else {
                                    line.to_owned()
                                },
                            )),
                    );
                }
            }
            pane.child(lines_box).into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::is_markdown_path;

    #[test]
    fn detects_markdown_extensions_case_insensitively() {
        assert!(is_markdown_path("README.md"));
        assert!(is_markdown_path("docs/guide.MARKDOWN"));
        assert!(is_markdown_path("page.mdx"));
        assert!(!is_markdown_path("src/main.rs"));
        assert!(!is_markdown_path("notes.md.txt"));
        assert!(!is_markdown_path("md"));
    }
}

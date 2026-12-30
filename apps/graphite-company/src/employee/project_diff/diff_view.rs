//! Diff-specific rendering for the project review panel.

use super::{DiffOutcome, ProjectDiffPanel};
use gpui_kit::{
    Context, ElementId, FontWeight, IntoElement,
    assets::IconName,
    component::{h_flex, v_flex},
    div,
    prelude::*,
    px,
};
use pg_canvas_ui::scroll::{floating_scrollbar, floating_scrollbar_both};
use pg_worktree::{DiffFile, WorkingDiff, WorktreeRepo};

fn status_label(status: &str) -> &'static str {
    let status = status.trim();
    if status == "??" {
        "新"
    } else if status.contains('R') {
        "改"
    } else if status.contains('A') {
        "增"
    } else if status.contains('D') {
        "删"
    } else if status.contains('M') {
        "改"
    } else if status.contains('C') {
        "复"
    } else {
        "变"
    }
}

fn status_color(status: &str, theme: &gpui_kit::component::Theme) -> gpui_kit::Hsla {
    let status = status.trim();
    if status == "??" || status.contains('A') {
        theme.success
    } else if status.contains('D') {
        theme.danger
    } else if status.contains('M') || status.contains('R') || status.contains('C') {
        theme.primary
    } else {
        theme.muted_foreground
    }
}
impl ProjectDiffPanel {
    pub(super) fn reload_diff(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        self.diff = None;
        self.selected_file = 0;
        self.hunk_cursor = 0;
        self.file_scroll.set_offset(Default::default());
        self.diff_scroll.set_offset(Default::default());
        cx.notify();
        let root = self.project.root_path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if !std::path::Path::new(&root).join(".git").exists() {
                        return DiffOutcome::NotGit;
                    }
                    let loaded = WorktreeRepo::open(&root)
                        .and_then(|repo| repo.working_diff())
                        .map_err(|error| error.to_string());
                    DiffOutcome::Loaded(loaded)
                })
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.loading = false;
                panel.selected_file = 0;
                panel.hunk_cursor = 0;
                panel.diff = Some(result);
                cx.notify();
            });
        })
        .detach();
    }

    fn select_file(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selected_file = index;
        self.hunk_cursor = 0;
        self.diff_scroll.set_offset(Default::default());
        cx.notify();
    }

    fn hunk_lines(file: &DiffFile) -> Vec<usize> {
        if file.binary || file.patch.is_empty() {
            return Vec::new();
        }
        file.patch
            .lines()
            .enumerate()
            .filter(|(_, line)| line.starts_with("@@"))
            .map(|(index, _)| index)
            .collect()
    }

    fn jump_hunk(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(DiffOutcome::Loaded(Ok(diff))) = &self.diff else {
            return;
        };
        let index = self.selected_file.min(diff.files.len().saturating_sub(1));
        let Some(file) = diff.files.get(index) else {
            return;
        };
        let hunks = Self::hunk_lines(file);
        if hunks.is_empty() {
            return;
        }
        if forward {
            self.hunk_cursor = (self.hunk_cursor + 1).min(hunks.len() - 1);
        } else {
            self.hunk_cursor = self.hunk_cursor.saturating_sub(1);
        }
        self.diff_scroll.scroll_to_item(hunks[self.hunk_cursor]);
        cx.notify();
    }

    fn file_list(
        &self,
        diff: &WorkingDiff,
        theme: &gpui_kit::component::Theme,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let mut list = v_flex()
            .id("project-diff-files")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.file_scroll)
            .p_2()
            .gap_1();
        for (index, file) in diff.files.iter().enumerate() {
            let selected = index == self.selected_file.min(diff.files.len() - 1);
            list = list.child(
                div()
                    .id(ElementId::named_usize("project-diff-file", index))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py(px(6.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(selected, |row| row.bg(theme.primary.alpha(0.14)))
                    .when(!selected, |row| row.hover(|style| style.bg(theme.muted)))
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(18.))
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(status_color(&file.status, theme))
                            .child(status_label(&file.status)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .child(file.path.clone()),
                    )
                    .on_click(cx.listener(move |panel, _, _, cx| panel.select_file(index, cx))),
            );
        }
        v_flex()
            .w(px(210.))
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
                            .child(format!("文件 · {}", diff.files.len())),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child(format!("分支 · {}", diff.branch)),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(list)
                    .child(floating_scrollbar(&self.file_scroll, cx)),
            )
    }

    fn code_view(
        &self,
        file: &DiffFile,
        theme: &gpui_kit::component::Theme,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let mut code = div()
            .id("project-diff-code")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_scroll()
            .track_scroll(&self.diff_scroll)
            .p_2()
            .font_family("monospace")
            .text_size(px(11.));
        if file.binary {
            code = code.child(
                div()
                    .text_color(theme.muted_foreground)
                    .child(file.patch.clone()),
            );
        } else if file.patch.is_empty() {
            code = code.child(
                div()
                    .text_color(theme.muted_foreground)
                    .child("该文件没有可显示的文本 diff"),
            );
        } else {
            for (line_index, line) in file.patch.lines().enumerate() {
                let color = if line.starts_with("@@") {
                    theme.primary
                } else if line.starts_with('+') && !line.starts_with("+++") {
                    theme.success
                } else if line.starts_with('-') && !line.starts_with("---") {
                    theme.danger
                } else if line.starts_with("diff ")
                    || line.starts_with("index ")
                    || line.starts_with("---")
                    || line.starts_with("+++")
                {
                    theme.muted_foreground
                } else {
                    theme.foreground
                };
                code = code.child(
                    h_flex()
                        .id(ElementId::named_usize("project-diff-line", line_index))
                        .items_start()
                        .gap_2()
                        .child(
                            div()
                                .w(px(38.))
                                .flex_shrink_0()
                                .text_color(theme.muted_foreground)
                                .child(format!("{}", line_index + 1)),
                        )
                        .child(
                            div()
                                .whitespace_nowrap()
                                .text_color(color)
                                .child(line.to_owned()),
                        ),
                );
            }
        }
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .child(
                h_flex()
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
                            .child(file.path.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "{} · +{} -{}",
                                status_label(&file.status),
                                file.additions,
                                file.deletions
                            )),
                    )
                    .when(!Self::hunk_lines(file).is_empty(), |header| {
                        let count = Self::hunk_lines(file).len();
                        let cursor = self.hunk_cursor.min(count - 1);
                        header
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(theme.muted_foreground)
                                    .child(format!("hunk {}/{}", cursor + 1, count)),
                            )
                            .child(self.window_button(
                                "project-diff-hunk-prev",
                                IconName::ChevronUp,
                                "上一处",
                                cx,
                                |panel, _, cx| panel.jump_hunk(false, cx),
                            ))
                            .child(self.window_button(
                                "project-diff-hunk-next",
                                IconName::ChevronDown,
                                "下一处",
                                cx,
                                |panel, _, cx| panel.jump_hunk(true, cx),
                            ))
                    }),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(code)
                    .child(floating_scrollbar_both(&self.diff_scroll, cx)),
            )
    }

    pub(super) fn diff_body(
        &self,
        theme: &gpui_kit::component::Theme,
        cx: &Context<Self>,
    ) -> gpui_kit::AnyElement {
        match &self.diff {
            None => div()
                .flex_1()
                .p(px(22.))
                .text_size(px(12.))
                .text_color(theme.muted_foreground)
                .child("正在读取 Git Diff…")
                .into_any_element(),
            Some(DiffOutcome::NotGit) => v_flex()
                .flex_1()
                .min_h_0()
                .p(px(22.))
                .gap_2()
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.foreground)
                        .child("该项目不是 Git 仓库"),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme.muted_foreground)
                        .child(format!("项目目录：{}", self.project.root_path)),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme.muted_foreground)
                        .child("普通项目目录没有 Git 分支与 Diff；可直接在左侧对话中让智能体在项目根目录读写文件。"),
                )
                .into_any_element(),
            Some(DiffOutcome::Loaded(Err(error))) => div()
                .flex_1()
                .p(px(22.))
                .text_size(px(12.))
                .text_color(theme.danger)
                .child(format!("读取 Git Diff 失败 · {error}"))
                .into_any_element(),
            Some(DiffOutcome::Loaded(Ok(diff))) if diff.files.is_empty() => div()
                .flex_1()
                .p(px(22.))
                .text_size(px(12.))
                .text_color(theme.muted_foreground)
                .child(format!(
                    "当前工作区干净，没有未提交的代码变化。\n分支 · {}",
                    diff.branch
                ))
                .into_any_element(),
            Some(DiffOutcome::Loaded(Ok(diff))) => {
                let index = self.selected_file.min(diff.files.len() - 1);
                let file = &diff.files[index];
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(self.file_list(diff, theme, cx))
                    .child(self.code_view(file, theme, cx))
                    .into_any_element()
            }
        }
    }
}

//! Structured tool-card renderers for `developer.*` outputs.

use super::approval::truncate_chars;
use super::tool_view::{
    CommandView, DiffLine, DiffLineKind, DiffView, PatchView, SearchView, TableView, ToolResultView,
};
use crate::company_workbench::developer_output::{FileListKind, FileListOutput, FileReadOutput};
use gpui_kit::{
    AnyElement, FontWeight, Hsla, IntoElement, ParentElement, Styled,
    component::{Theme, h_flex, v_flex},
    div, px,
};

const MAX_DIFF_FILES: usize = 12;
const MAX_DIFF_LINES: usize = 120;
const MAX_LIST_ROWS: usize = 40;

pub(super) fn render_tool_view(view: &ToolResultView, color: Hsla, theme: &Theme) -> AnyElement {
    match view {
        ToolResultView::Command(view) => command_view(view, color, theme),
        ToolResultView::Diff(view) => diff_view(view, theme),
        ToolResultView::Patch(view) => patch_view(view, theme),
        ToolResultView::Search(view) => search_view(view, theme),
        ToolResultView::FileList(view) => file_list_view(view, theme),
        ToolResultView::FileRead(view) => file_read_view(view, theme),
        ToolResultView::Table(view) => table_view(view, theme),
        ToolResultView::Fields(fields) => fields_view(fields, theme),
    }
}

fn view_card(theme: &Theme) -> gpui_kit::Div {
    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(5.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme.border.alpha(0.5))
        .bg(theme.muted.alpha(0.18))
        .px(px(7.))
        .py(px(6.))
        .text_size(px(10.5))
}

fn fields_view(fields: &[(String, String)], theme: &Theme) -> AnyElement {
    let mut card = view_card(theme);
    for (label, value) in fields {
        card = card.child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap(px(6.))
                .items_start()
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(theme.muted_foreground)
                        .child(label.clone()),
                )
                .child(
                    div()
                        .min_w_0()
                        .text_color(theme.foreground)
                        .child(value.clone()),
                ),
        );
    }
    card.into_any_element()
}

fn command_view(view: &CommandView, color: Hsla, theme: &Theme) -> AnyElement {
    let mut card = view_card(theme);
    let mut badges = h_flex().w_full().flex_wrap().gap(px(6.));
    for (label, value) in &view.summary {
        let tint = if label == "退出码" && value != "0" && value != "—" {
            theme.danger
        } else if label == "状态" && value == "running" {
            theme.primary
        } else {
            theme.foreground
        };
        badges = badges.child(
            h_flex()
                .gap(px(4.))
                .items_center()
                .child(
                    div()
                        .text_size(px(9.5))
                        .text_color(theme.muted_foreground)
                        .child(label.clone()),
                )
                .child(
                    div()
                        .text_size(px(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tint)
                        .child(value.clone()),
                ),
        );
    }
    card = card.child(badges);
    if let Some((kind, hint)) = &view.diagnosis {
        card = card.child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap(px(2.))
                .rounded(px(5.))
                .border_1()
                .border_color(theme.primary.alpha(0.4))
                .bg(theme.primary.alpha(0.08))
                .px(px(6.))
                .py(px(4.))
                .child(
                    div()
                        .text_size(px(9.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.primary)
                        .child(format!("诊断 · {kind}")),
                )
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(theme.foreground)
                        .child(hint.clone()),
                ),
        );
    }
    if !view.output.trim().is_empty() {
        card = card.child(code_block(&view.output, 40, 4000, color, theme));
    }
    if view.truncated {
        let note = match &view.full_output_path {
            Some(path) => format!("输出已截断 · 完整日志：{path}"),
            None => "输出已截断".to_owned(),
        };
        card = card.child(
            div()
                .text_size(px(9.5))
                .text_color(theme.muted_foreground)
                .child(note),
        );
    }
    card.into_any_element()
}

fn diff_view(view: &DiffView, theme: &Theme) -> AnyElement {
    let mut card = view_card(theme);
    if let Some(branch) = &view.branch {
        card = card.child(
            div()
                .text_size(px(9.5))
                .text_color(theme.muted_foreground)
                .child(format!("分支 · {branch}")),
        );
    }
    if let Some(note) = &view.note {
        card = card.child(
            div()
                .text_size(px(9.5))
                .text_color(theme.muted_foreground)
                .child(note.clone()),
        );
    }
    if view.files.is_empty() {
        card = card.child(
            div()
                .text_color(theme.muted_foreground)
                .child("没有变更文件"),
        );
    }
    for (index, file) in view.files.iter().take(MAX_DIFF_FILES).enumerate() {
        if index > 0 {
            card = card.child(div().w_full().h(px(1.)).bg(theme.border.alpha(0.5)));
        }
        let mut header = h_flex()
            .w_full()
            .min_w_0()
            .gap(px(6.))
            .items_center()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.foreground)
                    .child(file.path.clone()),
            );
        if let Some(status) = &file.status {
            header = header.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(9.5))
                    .text_color(theme.muted_foreground)
                    .child(status.trim().to_owned()),
            );
        }
        if let Some(additions) = file.additions {
            header = header.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(9.5))
                    .text_color(theme.success)
                    .child(format!("+{additions}")),
            );
        }
        if let Some(deletions) = file.deletions {
            header = header.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(9.5))
                    .text_color(theme.danger)
                    .child(format!("-{deletions}")),
            );
        }
        card = card.child(header);
        if file.lines.is_empty() {
            card = card.child(
                div()
                    .text_size(px(10.))
                    .text_color(theme.muted_foreground)
                    .child("（无文本 diff）"),
            );
            continue;
        }
        let mut lines = v_flex()
            .w_full()
            .min_w_0()
            .font_family(theme.mono_font_family.clone())
            .text_size(px(10.));
        for line in file.lines.iter().take(MAX_DIFF_LINES) {
            let tint = match line.kind {
                DiffLineKind::Add => theme.success,
                DiffLineKind::Delete => theme.danger,
                DiffLineKind::Hunk => theme.primary,
                DiffLineKind::Meta => theme.muted_foreground,
                DiffLineKind::Context => theme.foreground,
            };
            lines = lines.child(
                div()
                    .min_w_0()
                    .whitespace_nowrap()
                    .text_color(tint)
                    .child(line.text.clone()),
            );
        }
        if file.lines.len() > MAX_DIFF_LINES {
            lines = lines.child(
                div()
                    .text_size(px(9.5))
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "… 已折叠其余 {} 行（完整内容保存在会话日志）",
                        file.lines.len() - MAX_DIFF_LINES
                    )),
            );
        }
        card = card.child(lines);
    }
    if view.files.len() > MAX_DIFF_FILES {
        card = card.child(
            div()
                .text_size(px(9.5))
                .text_color(theme.muted_foreground)
                .child(format!(
                    "… 另有 {} 个文件未展开（完整内容保存在会话日志）",
                    view.files.len() - MAX_DIFF_FILES
                )),
        );
    }
    card.into_any_element()
}

fn patch_view(view: &PatchView, theme: &Theme) -> AnyElement {
    let mut card = view_card(theme);
    for row in &view.rows {
        card = card.child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap(px(6.))
                .items_center()
                .child(
                    div()
                        .flex_shrink_0()
                        .rounded(px(4.))
                        .bg(theme.primary.alpha(0.14))
                        .px(px(4.))
                        .py(px(1.))
                        .text_size(px(9.5))
                        .text_color(theme.primary)
                        .child(row.label.clone()),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .font_family(theme.mono_font_family.clone())
                        .text_color(theme.foreground)
                        .child(match &row.destination {
                            Some(destination) => format!("{} → {destination}", row.path),
                            None => row.path.clone(),
                        }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(9.5))
                        .text_color(theme.success)
                        .child(row.status.clone()),
                ),
        );
    }
    if !view.diff.is_empty() {
        card = card.child(diff_lines(&view.diff, MAX_DIFF_LINES, theme));
    }
    card.into_any_element()
}

fn diff_lines(lines: &[DiffLine], max_lines: usize, theme: &Theme) -> gpui_kit::Div {
    let mut block = v_flex()
        .w_full()
        .min_w_0()
        .font_family(theme.mono_font_family.clone())
        .text_size(px(10.));
    for line in lines.iter().take(max_lines) {
        let tint = match line.kind {
            DiffLineKind::Add => theme.success,
            DiffLineKind::Delete => theme.danger,
            DiffLineKind::Hunk => theme.primary,
            DiffLineKind::Meta => theme.muted_foreground,
            DiffLineKind::Context => theme.foreground,
        };
        block = block.child(
            div()
                .min_w_0()
                .whitespace_nowrap()
                .text_color(tint)
                .child(line.text.clone()),
        );
    }
    if lines.len() > max_lines {
        block = block.child(
            div()
                .text_size(px(9.5))
                .text_color(theme.muted_foreground)
                .child(format!(
                    "… 已折叠其余 {} 行（完整内容保存在会话日志）",
                    lines.len() - max_lines
                )),
        );
    }
    block
}

fn search_view(view: &SearchView, theme: &Theme) -> AnyElement {
    let mut card = view_card(theme);
    card = card.child(
        div()
            .text_size(px(9.5))
            .text_color(theme.muted_foreground)
            .child(format!(
                "搜索 `{}` · {} 处匹配{}",
                view.pattern,
                view.hits.len(),
                if view.truncated {
                    "（已截断）"
                } else {
                    ""
                }
            )),
    );
    for hit in view.hits.iter().take(MAX_LIST_ROWS) {
        card = card.child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap(px(1.))
                .child(
                    div()
                        .font_family(theme.mono_font_family.clone())
                        .text_size(px(10.))
                        .text_color(theme.primary)
                        .child(format!("{}:{}:{}", hit.path, hit.line, hit.column)),
                )
                .child(
                    div()
                        .min_w_0()
                        .font_family(theme.mono_font_family.clone())
                        .text_size(px(10.))
                        .text_color(theme.foreground)
                        .child(hit.preview.clone()),
                ),
        );
        for (line, text) in &hit.context {
            card = card.child(
                div()
                    .font_family(theme.mono_font_family.clone())
                    .text_size(px(9.5))
                    .text_color(theme.muted_foreground)
                    .child(format!("  {line}  {text}")),
            );
        }
    }
    if view.hits.len() > MAX_LIST_ROWS {
        card = card.child(
            div()
                .text_size(px(9.5))
                .text_color(theme.muted_foreground)
                .child(format!(
                    "… 另有 {} 处匹配未展开",
                    view.hits.len() - MAX_LIST_ROWS
                )),
        );
    }
    if let Some(path) = &view.full_results_path {
        card = card.child(
            div()
                .text_size(px(9.5))
                .text_color(theme.muted_foreground)
                .child(format!("完整结果：{path}")),
        );
    }
    card.into_any_element()
}

fn file_list_view(view: &FileListOutput, theme: &Theme) -> AnyElement {
    let mut card = view_card(theme);
    card = card.child(
        div()
            .text_size(px(9.5))
            .text_color(theme.muted_foreground)
            .child(format!("{} · {} 项", view.workspace, view.entries.len())),
    );
    for entry in view.entries.iter().take(MAX_LIST_ROWS) {
        card = card.child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap(px(6.))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(9.5))
                        .text_color(theme.muted_foreground)
                        .child(match entry.kind {
                            FileListKind::Dir => "目录",
                            FileListKind::File => "文件",
                        }),
                )
                .child(
                    div()
                        .min_w_0()
                        .font_family(theme.mono_font_family.clone())
                        .text_color(theme.foreground)
                        .child(entry.path.clone()),
                ),
        );
    }
    if view.entries.len() > MAX_LIST_ROWS {
        card = card.child(
            div()
                .text_size(px(9.5))
                .text_color(theme.muted_foreground)
                .child(format!(
                    "… 另有 {} 项未展开",
                    view.entries.len() - MAX_LIST_ROWS
                )),
        );
    }
    card.into_any_element()
}

fn file_read_view(view: &FileReadOutput, theme: &Theme) -> AnyElement {
    let mut card = view_card(theme);
    card = card.child(
        h_flex()
            .w_full()
            .min_w_0()
            .gap(px(6.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.foreground)
                    .child(view.path.clone()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(9.5))
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "行 {}–{} / {}",
                        view.start_line, view.end_line, view.total_lines
                    )),
            ),
    );
    card = card.child(code_block(&view.content, 40, 4000, theme.foreground, theme));
    if view.truncated {
        card = card.child(
            div()
                .text_size(px(9.5))
                .text_color(theme.muted_foreground)
                .child("内容已截断（可用 start_line/end_line 继续读取）"),
        );
    }
    card.into_any_element()
}

fn table_view(view: &TableView, theme: &Theme) -> AnyElement {
    let mut card = view_card(theme);
    if view.rows.is_empty() {
        card = card.child(div().text_color(theme.muted_foreground).child("（空列表）"));
    } else {
        let mut header = h_flex().w_full().min_w_0().gap(px(8.));
        for title in &view.headers {
            header = header.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(9.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.muted_foreground)
                    .child(*title),
            );
        }
        card = card.child(header);
        for row in view.rows.iter().take(MAX_LIST_ROWS) {
            let mut line = h_flex().w_full().min_w_0().gap(px(8.));
            for (index, value) in row.iter().enumerate() {
                let tint = if index == 1 && value == "running" {
                    theme.primary
                } else if index == 1 && value == "exited" {
                    theme.success
                } else {
                    theme.foreground
                };
                line = line.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(theme.mono_font_family.clone())
                        .text_size(px(10.))
                        .text_color(tint)
                        .child(value.clone()),
                );
            }
            card = card.child(line);
        }
        if view.rows.len() > MAX_LIST_ROWS {
            card = card.child(
                div()
                    .text_size(px(9.5))
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "… 另有 {} 行未展开",
                        view.rows.len() - MAX_LIST_ROWS
                    )),
            );
        }
    }
    if let Some(note) = &view.note {
        card = card.child(
            div()
                .text_size(px(9.5))
                .text_color(theme.muted_foreground)
                .child(note.clone()),
        );
    }
    card.into_any_element()
}

pub(super) fn code_block(
    text: &str,
    max_lines: usize,
    max_chars: usize,
    color: Hsla,
    theme: &Theme,
) -> AnyElement {
    let char_count = text.chars().count();
    let clipped = if char_count > max_chars {
        truncate_chars(text, max_chars)
    } else {
        text.to_owned()
    };
    let lines: Vec<&str> = clipped.lines().collect();
    let truncated = char_count > max_chars || lines.len() > max_lines;
    let mut block = v_flex()
        .w_full()
        .min_w_0()
        .gap(px(1.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme.border.alpha(0.5))
        .bg(theme.muted.alpha(0.22))
        .px(px(7.))
        .py(px(5.))
        .font_family(theme.mono_font_family.clone())
        .text_size(px(10.5))
        .text_color(color);
    for line in lines.iter().take(max_lines) {
        block = block.child(div().min_w_0().child((*line).to_owned()));
    }
    if truncated {
        block = block.child(
            div()
                .text_size(px(9.5))
                .text_color(theme.muted_foreground)
                .child("…（已截断，完整内容保存在会话日志）"),
        );
    }
    block.into_any_element()
}

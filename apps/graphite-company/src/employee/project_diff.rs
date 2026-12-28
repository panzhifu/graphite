//! Right-side Git diff panel for a selected project node.

use gpui_kit::{
    Context, ElementId, EventEmitter, FocusHandle, FontWeight, IntoElement, Render, ScrollHandle,
    SharedString, TestSupportExt, Window,
    assets::IconName,
    component::{ActiveTheme, Icon, h_flex, v_flex},
    div,
    prelude::*,
    px,
};
use pg_canvas_ui::scroll::{floating_scrollbar, floating_scrollbar_both};
use pg_employee::directory::compat::Project;
use pg_worktree::{DiffFile, WorkingDiff, WorktreeRepo};

pub(super) enum ProjectDiffPanelEvent {
    Close,
}

enum DiffOutcome {
    Loaded(Result<WorkingDiff, String>),
    NotGit,
}

pub(super) struct ProjectDiffPanel {
    project: Project,
    diff: Option<DiffOutcome>,
    loading: bool,
    focus: FocusHandle,
    selected_file: usize,
    file_scroll: ScrollHandle,
    diff_scroll: ScrollHandle,
}

impl EventEmitter<ProjectDiffPanelEvent> for ProjectDiffPanel {}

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
    pub(super) fn new(project: Project, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut panel = Self {
            project,
            diff: None,
            loading: true,
            focus,
            selected_file: 0,
            file_scroll: ScrollHandle::new(),
            diff_scroll: ScrollHandle::new(),
        };
        panel.reload(cx);
        panel
    }

    pub(super) fn matches_project(&self, project_id: &str) -> bool {
        self.project.project_id == project_id
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.loading && self.diff.is_some() {
            return;
        }
        self.loading = true;
        self.diff = None;
        self.selected_file = 0;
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
                panel.diff = Some(result);
                cx.notify();
            });
        })
        .detach();
    }

    fn select_file(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selected_file = index;
        self.diff_scroll.set_offset(Default::default());
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(ProjectDiffPanelEvent::Close);
    }

    fn button(
        &self,
        id: impl Into<ElementId>,
        icon: IconName,
        label: impl Into<SharedString>,
        cx: &Context<Self>,
        click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .gap(px(5.))
            .h(px(30.))
            .px(px(9.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.secondary.alpha(0.25))
            .text_size(px(12.))
            .cursor_pointer()
            .text_color(theme.muted_foreground)
            .hover(move |style| style.bg(theme.muted).text_color(theme.foreground))
            .child(Icon::new(icon).size(px(13.)))
            .child(label.into())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus.focus(window, cx);
                click(this, cx);
            }))
            .test_support()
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
                    ),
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

    fn body(&self, theme: &gpui_kit::component::Theme, cx: &Context<Self>) -> impl IntoElement {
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

impl Render for ProjectDiffPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let not_git = matches!(self.diff, Some(DiffOutcome::NotGit));
        let header = h_flex()
            .w_full()
            .h(px(64.))
            .flex_shrink_0()
            .px(px(16.))
            .gap(px(10.))
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.background)
            .child(
                div()
                    .size(px(34.))
                    .flex_shrink_0()
                    .rounded(px(10.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(theme.primary.alpha(0.12))
                    .border_1()
                    .border_color(theme.primary.alpha(0.18))
                    .child(
                        Icon::new(if not_git {
                            IconName::FolderKanban
                        } else {
                            IconName::GitBranch
                        })
                        .size(px(16.))
                        .text_color(theme.primary),
                    ),
            )
            .child(
                v_flex()
                    .min_w(px(0.))
                    .flex_1()
                    .gap(px(2.))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.project.name.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child(format!("{} · 项目工作区差异", self.project.project_id)),
                    ),
            )
            .child(self.button(
                "project-diff-refresh",
                IconName::RefreshCw,
                "刷新",
                cx,
                |panel, cx| panel.reload(cx),
            ))
            .child(self.button(
                "project-diff-close",
                IconName::X,
                "关闭",
                cx,
                |panel, cx| panel.close(cx),
            ));
        v_flex()
            .size_full()
            .rounded(px(14.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .shadow_sm()
            .overflow_hidden()
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .child(self.body(theme, cx)),
            )
    }
}

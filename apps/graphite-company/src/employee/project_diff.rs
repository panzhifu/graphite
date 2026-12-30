//! Right-side project review panel: directory tree + file editor by default,
//! with a toolbar toggle to the working-tree Git Diff review view.

mod diff_view;
mod file_view;
mod tree_view;

use std::collections::{BTreeSet, HashMap};

use crate::company_workbench::project_files::{self, ProjectEntry};
use gpui_kit::{
    Context, ElementId, Entity, EventEmitter, FocusHandle, Focusable as _, FontWeight, IntoElement,
    Render, ScrollHandle, SharedString, TestSupportExt, Window,
    assets::IconName,
    component::{
        ActiveTheme, Icon, h_flex,
        input::{InputEvent, InputState, TextareaState},
        v_flex,
    },
    div,
    prelude::*,
    px,
};
use pg_employee::directory::compat::Project;
use pg_worktree::WorkingDiff;

pub(super) enum ProjectDiffPanelEvent {
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReviewMode {
    Tree,
    Diff,
}

pub(super) enum DiffOutcome {
    Loaded(Result<WorkingDiff, String>),
    NotGit,
}

struct FileEditor {
    path: String,
    textarea: Entity<TextareaState>,
    original_sha256: String,
    dirty: bool,
    editing: bool,
}

pub(super) struct ProjectDiffPanel {
    project: Project,
    mode: ReviewMode,
    diff: Option<DiffOutcome>,
    loading: bool,
    focus: FocusHandle,
    selected_file: usize,
    hunk_cursor: usize,
    file_scroll: ScrollHandle,
    diff_scroll: ScrollHandle,
    tree_children: HashMap<String, Result<Vec<ProjectEntry>, String>>,
    tree_expanded: BTreeSet<String>,
    tree_selected: Option<String>,
    tree_scroll: ScrollHandle,
    tree_filter_input: Entity<InputState>,
    tree_filter: String,
    editor: Option<FileEditor>,
    editor_message: Option<(bool, String)>,
    file_find_input: Entity<InputState>,
    file_find: String,
    review_scroll: ScrollHandle,
}

impl EventEmitter<ProjectDiffPanelEvent> for ProjectDiffPanel {}

impl ProjectDiffPanel {
    pub(super) fn new(project: Project, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let tree_filter_input = cx.new(|cx| InputState::new(window, cx).placeholder("筛选文件…"));
        cx.subscribe_in(
            &tree_filter_input,
            window,
            |panel, _input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    panel.tree_filter = panel
                        .tree_filter_input
                        .read(cx)
                        .value()
                        .trim()
                        .to_lowercase();
                    cx.notify();
                }
            },
        )
        .detach();
        let file_find_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("定位行号或搜索文件内容…"));
        cx.subscribe_in(
            &file_find_input,
            window,
            |panel, _input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    panel.file_find = panel.file_find_input.read(cx).value().to_string();
                    panel.apply_file_find(cx);
                    cx.notify();
                }
            },
        )
        .detach();
        let mut panel = Self {
            project,
            mode: ReviewMode::Tree,
            diff: None,
            loading: false,
            focus,
            selected_file: 0,
            hunk_cursor: 0,
            file_scroll: ScrollHandle::new(),
            diff_scroll: ScrollHandle::new(),
            tree_children: HashMap::new(),
            tree_expanded: BTreeSet::new(),
            tree_selected: None,
            tree_scroll: ScrollHandle::new(),
            tree_filter_input,
            tree_filter: String::new(),
            editor: None,
            editor_message: None,
            file_find_input,
            file_find: String::new(),
            review_scroll: ScrollHandle::new(),
        };
        panel.reload_tree();
        panel
    }

    pub(super) fn matches_project(&self, project_id: &str) -> bool {
        self.project.project_id == project_id
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(ProjectDiffPanelEvent::Close);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        match self.mode {
            ReviewMode::Tree => {
                self.reload_tree();
                self.tree_scroll.set_offset(Default::default());
                cx.notify();
            }
            ReviewMode::Diff => self.reload_diff(cx),
        }
    }

    fn set_mode(&mut self, mode: ReviewMode, cx: &mut Context<Self>) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        self.editor_message = None;
        match mode {
            ReviewMode::Tree => {
                self.reload_tree();
                self.tree_scroll.set_offset(Default::default());
                cx.notify();
            }
            ReviewMode::Diff => self.reload_diff(cx),
        }
        self.hunk_cursor = 0;
    }

    fn reload_tree(&mut self) {
        let root = self.project.root_path.clone();
        let mut directories = vec![String::new()];
        for directory in &self.tree_expanded {
            if !directories.contains(directory) {
                directories.push(directory.clone());
            }
        }
        self.tree_children.clear();
        for directory in directories {
            let result = project_files::list_directory(&root, &directory);
            self.tree_children.insert(directory, result);
        }
    }

    fn load_directory(&mut self, path: &str) {
        if self.tree_children.contains_key(path) {
            return;
        }
        let result = project_files::list_directory(&self.project.root_path, path);
        self.tree_children.insert(path.to_owned(), result);
    }

    fn toggle_directory(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.tree_expanded.contains(path) {
            self.tree_expanded.remove(path);
        } else {
            self.tree_expanded.insert(path.to_owned());
            self.load_directory(path);
        }
        cx.notify();
    }

    fn open_file(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = &self.editor {
            if editor.path == path {
                if editor.editing {
                    editor.textarea.focus_handle(cx).focus(window, cx);
                } else {
                    self.focus.focus(window, cx);
                }
                cx.notify();
                return;
            }
            if editor.dirty {
                self.editor_message = Some((false, "当前文件有未保存修改，请先保存或还原".into()));
                cx.notify();
                return;
            }
        }
        self.load_file(path, window, cx);
    }

    fn load_file(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        match project_files::read_text_file(&self.project.root_path, path) {
            Ok(file) => {
                let content = file.content;
                let textarea = cx.new(|cx| {
                    let mut state = TextareaState::new(window, cx).soft_wrap(true);
                    state.set_value(content, window, cx);
                    state
                });
                cx.subscribe_in(&textarea, window, |panel, _, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        if let Some(editor) = panel.editor.as_mut() {
                            editor.dirty = true;
                        }
                        if panel.editor_message.as_ref().is_some_and(|(ok, _)| *ok) {
                            panel.editor_message = None;
                        }
                        cx.notify();
                    }
                })
                .detach();
                textarea.focus_handle(cx).focus(window, cx);
                self.tree_selected = Some(path.to_owned());
                self.editor = Some(FileEditor {
                    path: file.path,
                    textarea,
                    original_sha256: file.sha256,
                    dirty: false,
                    editing: false,
                });
                self.editor_message = None;
            }
            Err(error) => {
                self.tree_selected = Some(path.to_owned());
                self.editor = None;
                self.editor_message = Some((false, error));
            }
        }
        cx.notify();
    }

    fn restore_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.editor.as_ref().map(|editor| editor.path.clone()) else {
            return;
        };
        self.load_file(&path, window, cx);
        if self.editor.is_some() {
            self.editor_message = Some((true, "已重新加载磁盘内容".into()));
        }
        cx.notify();
    }

    fn save_file(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let content = editor.textarea.read(cx).value().to_string();
        let path = editor.path.clone();
        let expected = editor.original_sha256.clone();
        let config_root = pg_config::FileConfigStore::default_directory();
        let result = project_files::save_text_file(
            &config_root,
            &self.project.root_path,
            &self.project.project_id,
            &path,
            &content,
            Some(&expected),
        );
        match result {
            Ok(saved) => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.original_sha256 = saved.sha256.clone();
                    editor.dirty = false;
                    editor.editing = false;
                }
                if saved.changed {
                    self.diff = None;
                    self.selected_file = 0;
                    self.editor_message = Some(if saved.audit_recorded {
                        (true, format!("已保存 {} · 已记录审计", saved.path))
                    } else {
                        (
                            true,
                            format!(
                                "已保存 {} · 审计记录失败：{}",
                                saved.path,
                                saved.audit_error.unwrap_or_else(|| "未知错误".into())
                            ),
                        )
                    });
                } else {
                    self.editor_message = Some((true, "内容没有变化".into()));
                }
            }
            Err(error) => {
                self.editor_message = Some((false, format!("保存失败 · {error}")));
            }
        }
        cx.notify();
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

    fn window_button(
        &self,
        id: &'static str,
        icon: IconName,
        label: &'static str,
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
            .gap(px(5.))
            .h(px(28.))
            .px(px(8.))
            .rounded(px(7.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.secondary.alpha(0.25))
            .text_size(px(11.))
            .cursor_pointer()
            .text_color(theme.muted_foreground)
            .hover(move |style| style.bg(theme.muted).text_color(theme.foreground))
            .child(Icon::new(icon).size(px(12.)))
            .child(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus.focus(window, cx);
                click(this, window, cx);
            }))
            .test_support()
    }

    fn mode_button(
        &self,
        id: &'static str,
        icon: IconName,
        label: &'static str,
        target: ReviewMode,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let active = self.mode == target;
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
            .border_color(if active {
                theme.primary.alpha(0.35)
            } else {
                theme.border
            })
            .bg(if active {
                theme.primary.alpha(0.14)
            } else {
                theme.secondary.alpha(0.25)
            })
            .text_size(px(12.))
            .cursor_pointer()
            .text_color(if active {
                theme.primary
            } else {
                theme.muted_foreground
            })
            .hover(move |style| style.bg(theme.muted).text_color(theme.foreground))
            .child(Icon::new(icon).size(px(13.)))
            .child(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus.focus(window, cx);
                this.set_mode(target, cx);
            }))
            .test_support()
    }

    fn tree_body(
        &self,
        theme: &gpui_kit::component::Theme,
        cx: &Context<Self>,
    ) -> gpui_kit::AnyElement {
        h_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(self.tree_sidebar(theme, cx))
            .child(self.editor_pane(theme, cx))
            .into_any_element()
    }
}

impl Render for ProjectDiffPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let subtitle = match self.mode {
            ReviewMode::Tree => "项目目录树 · 代码审阅",
            ReviewMode::Diff => "项目工作区 Diff 审阅",
        };
        let icon = match self.mode {
            ReviewMode::Tree => IconName::FolderTree,
            ReviewMode::Diff => IconName::GitCompare,
        };
        let header = h_flex()
            .w_full()
            .h(px(64.))
            .flex_shrink_0()
            .px(px(16.))
            .gap(px(8.))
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
                    .child(Icon::new(icon).size(px(16.)).text_color(theme.primary)),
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
                            .child(format!("{} · {subtitle}", self.project.project_id)),
                    ),
            )
            .child(self.mode_button(
                "project-view-tree",
                IconName::FolderTree,
                "目录树",
                ReviewMode::Tree,
                cx,
            ))
            .child(self.mode_button(
                "project-view-diff",
                IconName::GitCompare,
                "Diff",
                ReviewMode::Diff,
                cx,
            ))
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
                    .child(match self.mode {
                        ReviewMode::Tree => self.tree_body(theme, cx),
                        ReviewMode::Diff => self.diff_body(theme, cx),
                    }),
            )
    }
}

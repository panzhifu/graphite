//! Project node management panel for the company workbench.

use crate::employee::store::{DirectoryStore, EmployeeStore as _};
use gpui_kit::{
    App, Context, ElementId, Entity, EventEmitter, FocusHandle, FontWeight, IntoElement,
    PathPromptOptions, Render, ScrollHandle, SharedString, TestSupportExt, Window,
    assets::IconName,
    component::{
        ActiveTheme, Icon, h_flex,
        input::{Input, InputState},
        v_flex,
    },
    div,
    prelude::*,
    px,
};
use pg_canvas_ui::scroll::floating_scrollbar;
use pg_employee::directory::compat::Project;
use std::path::Path;

pub(super) enum ProjectPanelEvent {
    Close,
}

pub(super) struct ProjectPanel {
    projects: Option<Result<Vec<Project>, String>>,
    loading: bool,
    busy: bool,
    focus: FocusHandle,
    scroll: ScrollHandle,
    form: Option<Form>,
    feedback: Option<Result<String, String>>,
    confirm_delete: Option<String>,
}

impl EventEmitter<ProjectPanelEvent> for ProjectPanel {}

enum FormMode {
    Create,
    Edit(Project),
}

struct Form {
    mode: FormMode,
    kind: String,
    name: Entity<InputState>,
    root: Entity<InputState>,
    branch: Entity<InputState>,
    description: Entity<InputState>,
}

enum Save {
    Create {
        name: String,
        kind: String,
        root: String,
        branch: String,
        description: String,
    },
    Update {
        id: String,
        name: String,
        kind: String,
        root: String,
        branch: String,
        description: String,
    },
    Archive {
        id: String,
        archived: bool,
    },
    Delete {
        id: String,
    },
}

impl Save {
    fn apply(self, store: &DirectoryStore) -> Result<String, String> {
        Ok(match self {
            Self::Create {
                name,
                kind,
                root,
                branch,
                description,
            } => {
                let id = store.add_project(&name, &kind, &root, &branch, &description)?;
                format!("已创建项目节点 {id} · {name}")
            }
            Self::Update {
                id,
                name,
                kind,
                root,
                branch,
                description,
            } => {
                store.update_project(&id, &name, &kind, &root, &branch, &description)?;
                format!("已更新项目节点 {id}")
            }
            Self::Archive { id, archived } => {
                store.set_project_archived(&id, archived)?;
                if archived {
                    format!("已归档项目节点 {id}")
                } else {
                    format!("已恢复项目节点 {id}")
                }
            }
            Self::Delete { id } => {
                store.delete_project(&id)?;
                format!("已删除项目节点 {id}")
            }
        })
    }
}

fn input(
    value: &str,
    hint: &'static str,
    window: &mut Window,
    cx: &mut Context<ProjectPanel>,
) -> Entity<InputState> {
    let state = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
    if !value.is_empty() {
        state.update(cx, |input, cx| {
            input.set_value(value.to_owned(), window, cx)
        });
    }
    state
}

fn value(input: &Entity<InputState>, cx: &App) -> String {
    input.read(cx).value().trim().to_owned()
}

fn kind_label(kind: &str) -> &'static str {
    match kind {
        "git_repo" => "Git 仓库",
        "graphite_project" => "Graphite 项目",
        _ => "普通目录",
    }
}

fn status_label(status: &str) -> &'static str {
    match status {
        "archived" => "已归档",
        _ => "进行中",
    }
}

fn detected_kind(root: &Path) -> &'static str {
    if root.join(".git").exists() {
        "git_repo"
    } else if root.join("project.json").is_file() && root.join("canvases").is_dir() {
        "graphite_project"
    } else {
        "folder"
    }
}

impl ProjectPanel {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut panel = Self {
            projects: None,
            loading: false,
            busy: false,
            focus,
            scroll: ScrollHandle::new(),
            form: None,
            feedback: None,
            confirm_delete: None,
        };
        panel.reload(cx);
        panel
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.busy {
            return;
        }
        self.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let store = DirectoryStore::open()?;
                    store.projects()
                })
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.loading = false;
                if let Err(error) = &result
                    && panel.feedback.is_none()
                {
                    panel.feedback = Some(Err(format!("读取项目失败 · {error}")));
                }
                panel.projects = Some(result);
                cx.notify();
            });
        })
        .detach();
    }

    fn run(&mut self, save: Option<Save>, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.feedback = None;
        self.confirm_delete = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (saved, projects) = cx
                .background_executor()
                .spawn(async move {
                    let store = match DirectoryStore::open() {
                        Ok(store) => store,
                        Err(error) => return (save.map(|_| Err(error)), None),
                    };
                    let saved = save.map(|save| save.apply(&store));
                    (saved, Some(store.projects()))
                })
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                panel.loading = false;
                let succeeded = matches!(saved, Some(Ok(_)));
                if let Some(saved) = saved {
                    if let Ok(message) = &saved {
                        panel.form = None;
                        panel.scroll.set_offset(Default::default());
                        panel.feedback = Some(Ok(message.clone()));
                    } else {
                        panel.feedback = Some(saved);
                    }
                }
                if let Some(projects) = projects {
                    if succeeded && panel.feedback.is_none() {
                        panel.feedback = Some(Ok("已刷新项目节点".into()));
                    }
                    panel.projects = Some(projects);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn begin_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_delete = None;
        self.feedback = None;
        self.form = Some(Form {
            mode: FormMode::Create,
            kind: "git_repo".into(),
            name: input("", "项目名称", window, cx),
            root: input("", "真实项目目录绝对路径", window, cx),
            branch: input("", "默认基线分支（Git 仓库留空自动识别）", window, cx),
            description: input("", "项目说明（可选）", window, cx),
        });
        cx.notify();
    }

    fn begin_edit(&mut self, project: &Project, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_delete = None;
        self.feedback = None;
        self.form = Some(Form {
            mode: FormMode::Edit(project.clone()),
            kind: project.kind.clone(),
            name: input(&project.name, "项目名称", window, cx),
            root: input(&project.root_path, "真实项目目录绝对路径", window, cx),
            branch: input(&project.default_branch, "默认基线分支", window, cx),
            description: input(&project.description, "项目说明（可选）", window, cx),
        });
        cx.notify();
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let kind = detected_kind(&path).to_owned();
            let root = path.to_string_lossy().into_owned();
            let _ = this.update_in(cx, |panel, window, cx| {
                let Some(form) = &mut panel.form else {
                    return;
                };
                form.kind = kind;
                form.root
                    .update(cx, |input, cx| input.set_value(root, window, cx));
                form.branch
                    .update(cx, |input, cx| input.set_value("", window, cx));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.form else {
            return;
        };
        let name = value(&form.name, cx);
        let kind = form.kind.clone();
        let root = value(&form.root, cx);
        let branch = value(&form.branch, cx);
        let description = value(&form.description, cx);
        let save = match &form.mode {
            FormMode::Create => Save::Create {
                name,
                kind,
                root,
                branch,
                description,
            },
            FormMode::Edit(project) => Save::Update {
                id: project.project_id.clone(),
                name,
                kind,
                root,
                branch,
                description,
            },
        };
        self.run(Some(save), cx);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        cx.emit(ProjectPanelEvent::Close);
    }

    fn button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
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
                    .on_click(cx.listener(move |panel, _, _, cx| {
                        if let Some(form) = &mut panel.form {
                            form.kind = kind.to_owned();
                            if kind != "git_repo" {
                                form.branch.update(cx, |_, cx| cx.notify());
                            }
                        }
                        cx.notify();
                    }))
            };
        let mut body = v_flex()
            .w_full()
            .gap_2()
            .p_3()
            .rounded(px(10.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted.alpha(0.28))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child("项目类型"),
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
                                |panel, window, cx| panel.browse(window, cx),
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
                .child(self.button("project-cancel", "取消", cx, |panel, _, cx| {
                    panel.form = None;
                    panel.feedback = None;
                    cx.notify();
                }))
                .child(self.button("project-save", "保存节点", cx, |panel, _, cx| {
                    panel.save(cx)
                })),
        )
    }
}

impl Render for ProjectPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let header = h_flex()
            .w_full()
            .h(px(64.))
            .flex_shrink_0()
            .px(px(22.))
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .child(Icon::new(IconName::FolderKanban).size(px(18.)))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("项目节点"),
            )
            .child(div().flex_1())
            .child(
                self.button("project-new", "＋ 新建", cx, |panel, window, cx| {
                    panel.begin_create(window, cx)
                }),
            )
            .child(self.button("project-refresh", "刷新", cx, |panel, _, cx| {
                panel.reload(cx)
            }))
            .child(self.button("project-close", "关闭", cx, |panel, _, cx| {
                panel.close(cx)
            }));
        let mut body = v_flex()
            .id("project-panel-body")
            .flex_1()
            .min_h_0()
            .w_full()
            .gap_2()
            .p(px(18.))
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
                        .p_2()
                        .text_size(px(12.))
                        .text_color(theme.muted_foreground)
                        .child("正在读取项目节点…"),
                );
            }
            Some(Err(error)) => {
                body = body.child(
                    div()
                        .p_2()
                        .text_size(px(12.))
                        .text_color(theme.danger)
                        .child(format!("读取项目节点失败 · {error}")),
                );
            }
            Some(Ok(projects)) if projects.is_empty() => {
                body = body.child(
                    div()
                        .p_2()
                        .text_size(px(12.))
                        .text_color(theme.muted_foreground)
                        .child("暂无项目节点。点击「＋ 新建」选择一个真实仓库或项目目录，登记后会作为节点保存在公司总览画布中。"),
                );
            }
            Some(Ok(projects)) => {
                for (index, project) in projects.iter().enumerate() {
                    let id = project.project_id.clone();
                    let edit_project = project.clone();
                    let delete_id = id.clone();
                    let archived = project.status == "archived";
                    let mut card = v_flex()
                        .w_full()
                        .gap_1()
                        .p_3()
                        .rounded(px(10.))
                        .border_1()
                        .border_color(theme.border)
                        .bg(if archived {
                            theme.muted.alpha(0.22)
                        } else {
                            theme.background
                        })
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(format!(
                                            "{} · {}",
                                            project.project_id, project.name
                                        )),
                                )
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
                                .text_size(px(11.))
                                .text_color(theme.muted_foreground)
                                .child(format!(
                                    "{} · {}",
                                    kind_label(&project.kind),
                                    project.root_path
                                )),
                        );
                    if !project.default_branch.is_empty() {
                        card = card.child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme.muted_foreground)
                                .child(format!("基线分支 · {}", project.default_branch)),
                        );
                    }
                    if !project.description.is_empty() {
                        card =
                            card.child(div().text_size(px(12.)).child(project.description.clone()));
                    }
                    let mut actions = h_flex().gap_1();
                    actions = actions.child(self.button(
                        ("project-edit", index),
                        "编辑",
                        cx,
                        move |panel, window, cx| panel.begin_edit(&edit_project, window, cx),
                    ));
                    actions = actions.child(self.button(
                        ("project-archive", index),
                        if archived { "恢复" } else { "归档" },
                        cx,
                        move |panel, _, cx| {
                            panel.run(
                                Some(Save::Archive {
                                    id: id.clone(),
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
                            move |panel, _, cx| {
                                panel.run(
                                    Some(Save::Delete {
                                        id: delete_id.clone(),
                                    }),
                                    cx,
                                )
                            },
                        ));
                    } else {
                        actions = actions.child(self.button(
                            ("project-delete", index),
                            "删除",
                            cx,
                            move |panel, _, cx| {
                                panel.confirm_delete = Some(delete_id.clone());
                                cx.notify();
                            },
                        ));
                    }
                    card = card.child(actions);
                    body = body.child(card);
                }
            }
        }
        v_flex()
            .size_full()
            .rounded(px(12.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .shadow_sm()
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

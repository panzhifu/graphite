//! Project node canvas: dedicated view for managing registered projects as nodes.

use crate::employee::store::{DirectoryStore, EmployeeStore as _};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, PathPromptOptions,
    ScrollHandle, Window, component::input::InputState,
};
use pg_employee::directory::compat::Project;
use std::path::Path;

mod render;

pub(super) enum ProjectCanvasEvent {
    Open(Project),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProjectFilter {
    All,
    Active,
    Archived,
}

impl ProjectFilter {
    fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Active => "进行中",
            Self::Archived => "已归档",
        }
    }
    fn matches(self, status: &str) -> bool {
        match self {
            Self::All => true,
            Self::Active => status != "archived",
            Self::Archived => status == "archived",
        }
    }
}

pub(super) struct ProjectCanvas {
    projects: Option<Result<Vec<Project>, String>>,
    loading: bool,
    busy: bool,
    focus: FocusHandle,
    scroll: ScrollHandle,
    form: Option<Form>,
    feedback: Option<Result<String, String>>,
    confirm_delete: Option<String>,
    filter: ProjectFilter,
}

impl EventEmitter<ProjectCanvasEvent> for ProjectCanvas {}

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
    cx: &mut Context<ProjectCanvas>,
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

impl ProjectCanvas {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut canvas = Self {
            projects: None,
            loading: false,
            busy: false,
            focus,
            scroll: ScrollHandle::new(),
            form: None,
            feedback: None,
            confirm_delete: None,
            filter: ProjectFilter::All,
        };
        canvas.reload(cx);
        canvas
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
            let _ = this.update(cx, |canvas, cx| {
                canvas.loading = false;
                if let Err(error) = &result
                    && canvas.feedback.is_none()
                {
                    canvas.feedback = Some(Err(format!("读取项目失败 · {error}")));
                }
                canvas.projects = Some(result);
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
            let _ = this.update(cx, |canvas, cx| {
                canvas.busy = false;
                canvas.loading = false;
                let succeeded = matches!(saved, Some(Ok(_)));
                if let Some(saved) = saved {
                    if let Ok(message) = &saved {
                        canvas.form = None;
                        canvas.scroll.set_offset(Default::default());
                        canvas.feedback = Some(Ok(message.clone()));
                    } else {
                        canvas.feedback = Some(saved);
                    }
                }
                if let Some(projects) = projects {
                    if succeeded && canvas.feedback.is_none() {
                        canvas.feedback = Some(Ok("已刷新项目节点".into()));
                    }
                    canvas.projects = Some(projects);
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
        self.scroll.set_offset(Default::default());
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
        self.scroll.set_offset(Default::default());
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
            let _ = this.update_in(cx, |canvas, window, cx| {
                let Some(form) = &mut canvas.form else {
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

    fn open_project(&mut self, project: &Project, cx: &mut Context<Self>) {
        if self.busy || self.form.is_some() {
            return;
        }
        cx.emit(ProjectCanvasEvent::Open(project.clone()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_filters_separate_active_and_archived() {
        assert!(ProjectFilter::All.matches("active"));
        assert!(ProjectFilter::All.matches("archived"));
        assert!(ProjectFilter::Active.matches("active"));
        assert!(!ProjectFilter::Active.matches("archived"));
        assert!(ProjectFilter::Archived.matches("archived"));
        assert!(!ProjectFilter::Archived.matches("active"));
    }
}

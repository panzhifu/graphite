//! Project node canvas: dedicated view for managing registered projects as nodes.

use crate::employee::store::{DirectoryStore, EmployeeStore as _};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, PathPromptOptions,
    ScrollHandle, Window, component::input::InputState,
};
use graphite_company_model::Priority;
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
    priority_filter: Option<Priority>,
}

impl EventEmitter<ProjectCanvasEvent> for ProjectCanvas {}

enum FormMode {
    Create,
    Edit(Project),
}

struct Form {
    mode: FormMode,
    name: Entity<InputState>,
    root: Entity<InputState>,
    branch: Entity<InputState>,
    description: Entity<InputState>,
    priority: Priority,
}

enum Save {
    Create {
        name: String,
        root: String,
        branch: String,
        description: String,
        priority: Priority,
    },
    Update {
        id: String,
        name: String,
        root: String,
        branch: String,
        description: String,
        priority: Priority,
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
                root,
                branch,
                description,
                priority,
            } => {
                let id = store.add_project(&name, &root, &branch, &description, priority)?;
                format!("已创建项目节点 {id} · {name}")
            }
            Self::Update {
                id,
                name,
                root,
                branch,
                description,
                priority,
            } => {
                store.update_project(&id, &name, &root, &branch, &description, priority)?;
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

fn folder_display_name(path: &Path) -> Option<String> {
    path.file_name()
        .map(|name| name.to_string_lossy().trim().to_owned())
        .filter(|name| !name.is_empty())
}

fn status_label(status: &str) -> &'static str {
    match status {
        "archived" => "已归档",
        _ => "进行中",
    }
}

fn sort_projects(projects: &mut [&Project]) {
    projects.sort_by(|a, b| {
        (a.status == "archived")
            .cmp(&(b.status == "archived"))
            .then_with(|| b.priority.cmp(&a.priority))
            .then_with(|| a.project_id.cmp(&b.project_id))
    });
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
            priority_filter: None,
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
        self.form = Some(Form {
            mode: FormMode::Create,
            name: input("", "留空则使用文件夹名称", window, cx),
            root: input("", "真实项目目录绝对路径", window, cx),
            branch: input("", "默认基线分支（Git 仓库留空自动识别）", window, cx),
            description: input("", "项目说明（可选）", window, cx),
            priority: Priority::Normal,
        });
        cx.notify();
    }

    fn begin_edit(&mut self, project: &Project, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_delete = None;
        self.feedback = None;
        self.form = Some(Form {
            mode: FormMode::Edit(project.clone()),
            name: input(&project.name, "项目名称", window, cx),
            root: input(&project.root_path, "真实项目目录绝对路径", window, cx),
            branch: input(
                &project.default_branch,
                "默认基线分支（Git 仓库留空自动识别）",
                window,
                cx,
            ),
            description: input(&project.description, "项目说明（可选）", window, cx),
            priority: project.priority,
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
            let folder_name = folder_display_name(&path);
            let root = path.to_string_lossy().into_owned();
            let _ = this.update_in(cx, |canvas, window, cx| {
                let Some(form) = &mut canvas.form else {
                    return;
                };
                let current_name = value(&form.name, cx);
                let current_root = value(&form.root, cx);
                let name_is_empty = current_name.is_empty();
                let name_was_derived = folder_display_name(Path::new(&current_root))
                    .is_some_and(|name| name == current_name);
                form.root
                    .update(cx, |input, cx| input.set_value(root, window, cx));
                form.branch
                    .update(cx, |input, cx| input.set_value("", window, cx));
                if (name_is_empty || name_was_derived)
                    && let Some(folder_name) = folder_name
                {
                    form.name
                        .update(cx, |input, cx| input.set_value(folder_name, window, cx));
                }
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
        let root = value(&form.root, cx);
        let mut name = value(&form.name, cx);
        if name.is_empty() {
            name = folder_display_name(Path::new(&root)).unwrap_or_default();
        }
        if name.is_empty() {
            self.feedback = Some(Err("请填写项目名称，或选择一个项目目录".into()));
            cx.notify();
            return;
        }
        let branch = value(&form.branch, cx);
        let description = value(&form.description, cx);
        let priority = form.priority;
        let save = match &form.mode {
            FormMode::Create => Save::Create {
                name,
                root,
                branch,
                description,
                priority,
            },
            FormMode::Edit(project) => Save::Update {
                id: project.project_id.clone(),
                name,
                root,
                branch,
                description,
                priority,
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

    #[test]
    fn projects_sort_active_first_then_priority() {
        let project = |id: &str, priority: Priority, status: &str| Project {
            project_id: id.into(),
            name: id.into(),
            root_path: "/tmp/demo".into(),
            default_branch: String::new(),
            description: String::new(),
            priority,
            status: status.into(),
            created_at: 0,
        };
        let low = project("PRJ-0001", Priority::Low, "active");
        let urgent = project("PRJ-0002", Priority::Urgent, "active");
        let archived_urgent = project("PRJ-0003", Priority::Urgent, "archived");
        let high = project("PRJ-0004", Priority::High, "active");
        let mut projects = vec![&low, &archived_urgent, &high, &urgent];
        sort_projects(&mut projects);
        let ids: Vec<&str> = projects
            .iter()
            .map(|project| project.project_id.as_str())
            .collect();
        assert_eq!(ids, ["PRJ-0002", "PRJ-0004", "PRJ-0001", "PRJ-0003"]);
    }

    #[test]
    fn folder_name_comes_from_last_path_component() {
        assert_eq!(
            folder_display_name(Path::new("/work/graphite")).as_deref(),
            Some("graphite")
        );
        assert_eq!(
            folder_display_name(Path::new("/work/graphite/")).as_deref(),
            Some("graphite")
        );
        assert_eq!(folder_display_name(Path::new("/")), None);
    }
}

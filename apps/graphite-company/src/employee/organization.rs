mod render;

use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, ScrollHandle, Window,
    component::input::InputState,
};
use pg_employee::directory::compat::{Department, Organization, RoleInfo, StaffEdit};

use super::store::{DirectoryStore, EmployeeStore};

pub(super) enum ManagementEvent {
    Close,
    Employee(String),
    Refresh,
}

pub(super) struct Management {
    store: DirectoryStore,
    organization: Option<Organization>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    form: Option<Form>,
    busy: bool,
    feedback: Option<Result<String, String>>,
}

impl EventEmitter<ManagementEvent> for Management {}

enum Change {
    Root(String),
    Department(Option<Department>),
    Supervisor {
        department_id: i64,
        current: Option<String>,
    },
    Role(Option<RoleInfo>),
    Trial,
    Dismiss {
        id: String,
        name: String,
    },
    DeleteDepartment(Department),
}

struct Form {
    kind: Change,
    name: Entity<InputState>,
    extra: Entity<InputState>,
    department: Option<i64>,
}

enum Save {
    Refresh,
    Root(String, String),
    Department(Option<Department>, String, Option<i64>),
    Supervisor {
        department_id: i64,
        supervisor: Option<String>,
    },
    Role {
        expected: Option<RoleInfo>,
        new_id: String,
        title: String,
        department: i64,
    },
    Trial(String, String),
    Dismiss {
        id: String,
        name: String,
    },
    DeleteDepartment {
        id: i64,
        name: String,
    },
}

impl Save {
    fn apply(self, company: &DirectoryStore) -> Result<String, String> {
        Ok(match self {
            Self::Refresh => "已从试用库刷新组织和员工。".into(),
            Self::Root(expected, name) => {
                company.set_root_name_if_current(&expected, &name)?;
                "已更新组织顶层名称。".into()
            }
            Self::Department(expected, name, parent) => {
                if let Some(expected) = expected {
                    company.edit_department_if_current(&expected, &name, parent)?;
                } else {
                    company.add_department(&name, parent)?;
                }
                format!("已保存部门「{name}」。")
            }
            Self::Supervisor {
                department_id,
                supervisor,
            } => {
                company.set_department_supervisor(department_id, supervisor.as_deref())?;
                format!(
                    "已更新部门总管：{}",
                    supervisor.as_deref().unwrap_or("未设置")
                )
            }
            Self::Role {
                expected,
                new_id,
                title,
                department,
            } => {
                if let Some(expected) = expected {
                    company.edit_role_if_current(&expected, &title, department)?;
                } else {
                    company.add_role(&new_id, &title, department)?;
                }
                format!("已保存岗位「{title}」。")
            }
            Self::Dismiss { id, name } => {
                company.dismiss_employee(&id)?;
                format!("已辞退 {name} · {id}，历史档案与工号已保留。")
            }
            Self::DeleteDepartment { id, name } => {
                company.delete_department(id)?;
                format!("已删除部门「{name}」。")
            }
            Self::Trial(name, direction) => {
                let id = company.add_trial(&StaffEdit {
                    name: name.clone(),
                    direction,
                    acting: None,
                    manager_id: None,
                    role_ids: Vec::new(),
                    skills: Vec::new(),
                })?;
                let display = company
                    .profile(&id, false)
                    .map(|profile| profile.display_number)
                    .unwrap_or_else(|_| id.clone());
                format!("已登记 {name} · {display}，可打开档案继续编辑。")
            }
        })
    }
}

fn input(
    value: &str,
    hint: &'static str,
    window: &mut Window,
    cx: &mut Context<Management>,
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

impl Management {
    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.run(None, cx);
    }

    pub(super) fn new(store: DirectoryStore, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut panel = Self {
            store,
            organization: None,
            focus,
            scroll: ScrollHandle::new(),
            form: None,
            busy: false,
            feedback: None,
        };
        panel.run(None, cx);
        panel
    }

    fn run(&mut self, save: Option<Save>, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.feedback = None;
        let company = self.store.clone();
        cx.spawn(async move |this, cx| {
            let (saved, data) = cx
                .background_executor()
                .spawn(async move {
                    let saved = save.map(|change| change.apply(&company));
                    (saved, company.organization())
                })
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                if matches!(saved, Some(Ok(_))) {
                    panel.form = None;
                    panel.scroll.set_offset(Default::default());
                    cx.emit(ManagementEvent::Refresh);
                }
                panel.feedback = saved;
                match data {
                    Ok(org) => panel.organization = Some(org),
                    Err(reason) => {
                        let prefix = match panel.feedback.take() {
                            Some(Ok(s)) | Some(Err(s)) => s,
                            None => String::new(),
                        };
                        panel.feedback = Some(Err(format!("{prefix} 读取组织失败，{reason}")));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn begin(&mut self, kind: Change, window: &mut Window, cx: &mut Context<Self>) {
        let (name, department, hint) = match &kind {
            Change::Root(expected) => (expected.as_str(), None, "顶层名称"),
            Change::Trial => ("", None, "员工姓名"),
            Change::Department(Some(d)) => (d.name.as_str(), d.parent_id, "部门名称"),
            Change::Department(None) => ("", None, "部门名称"),
            Change::Supervisor { current, .. } => (
                current.as_deref().unwrap_or(""),
                None,
                "部门总管工号（留空清除）",
            ),
            Change::Role(Some(r)) => (r.title.as_str(), Some(r.department_id), "岗位名称"),
            Change::Role(None) => ("", None, "岗位名称"),
            Change::Dismiss { .. } => ("", None, ""),
            Change::DeleteDepartment(_) => ("", None, ""),
        };
        self.form = Some(Form {
            name: input(name, hint, window, cx),
            kind,
            extra: input("", "", window, cx),
            department,
        });
        self.feedback = None;
        self.scroll.set_offset(Default::default());
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.form else { return };
        let name = value(&form.name, cx);
        let change = match &form.kind {
            Change::Root(expected) => Save::Root(expected.clone(), name),
            Change::Department(expected) => {
                Save::Department(expected.clone(), name, form.department)
            }
            Change::Supervisor { department_id, .. } => Save::Supervisor {
                department_id: *department_id,
                supervisor: (!name.is_empty()).then_some(name),
            },
            Change::Trial => Save::Trial(name, value(&form.extra, cx)),
            Change::Dismiss { id, name } => Save::Dismiss {
                id: id.clone(),
                name: name.clone(),
            },
            Change::DeleteDepartment(department) => Save::DeleteDepartment {
                id: department.id,
                name: department.name.clone(),
            },
            Change::Role(expected) => {
                let Some(department) = form.department else {
                    self.feedback = Some(Err("请先选择岗位归属部门。".into()));
                    cx.notify();
                    return;
                };
                Save::Role {
                    expected: expected.clone(),
                    new_id: value(&form.extra, cx),
                    title: name,
                    department,
                }
            }
        };
        self.run(Some(change), cx)
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            if self.form.take().is_none() {
                cx.emit(ManagementEvent::Close);
            }
            self.feedback = None;
            self.scroll.set_offset(Default::default());
            cx.notify();
        }
        cx.stop_propagation();
    }
}

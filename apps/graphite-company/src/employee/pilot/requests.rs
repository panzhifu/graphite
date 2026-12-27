use super::{
    Confirmation, Context, Drawer, EmployeeView, Memory, Profile, Sender, Tag, WeakEntity,
};
use crate::employee::store::{DirectoryStore, EmployeeStore};

pub(super) const PAGE: usize = 20;

#[derive(Clone)]
pub(super) struct Query {
    pub all: bool,
    pub term: String,
    pub limit: usize,
}
impl Default for Query {
    fn default() -> Self {
        Self {
            all: false,
            term: String::new(),
            limit: PAGE,
        }
    }
}

pub(super) struct Snapshot {
    pub profile: Profile,
    pub organization: pg_employee::directory::compat::Organization,
    pub dictionary: Vec<Tag>,
    pub memories: Result<Vec<Memory>, String>,
}

impl Snapshot {
    fn read(company: &DirectoryStore, id: &str, query: &Query) -> Result<Self, String> {
        let profile = company.profile(id, false)?;
        Ok(Self {
            profile,
            organization: company.organization()?,
            dictionary: company.tags()?,
            memories: company
                .find_memories((!query.all).then_some(id), &query.term, query.limit + 1)
                .map(|mut rows| {
                    // Match the full record in the service, then discard evidence before UI handoff.
                    if query.all {
                        for row in &mut rows {
                            row.evidence = String::new();
                        }
                    }
                    rows
                }),
        })
    }
}

pub(super) enum Action {
    Read,
    Staff(
        Box<(
            pg_employee::directory::compat::StaffEdit,
            pg_employee::directory::compat::StaffEdit,
            String,
        )>,
    ),
    Department(Option<String>),
    Tag {
        shared: Option<i64>,
        kind: &'static str,
        name: String,
        description: String,
        evidence: Option<String>,
    },
    RemoveTag(i64),
    Remember {
        project: String,
        module: String,
        summary: String,
        evidence: String,
    },
    Verify(i64),
    Disable(i64),
    Enable(i64),
    Forget(i64),
    Archive(String),
    Restore(String),
    Choices {
        old: i64,
        project: String,
        module: String,
    },
    Replace(i64, i64),
}

enum Outcome {
    Read,
    Choices(Confirmation),
    Saved(String),
}

impl Action {
    fn apply(self, c: &DirectoryStore, id: &str) -> Result<Outcome, String> {
        let message = match self {
            Self::Read => return Ok(Outcome::Read),
            Self::Staff(change) => {
                c.update_profile(id, &change.0, &change.1, &change.2)?;
                "已保存个人档案。".into()
            }
            Self::Choices {
                old,
                project,
                module,
            } => {
                let mut choices = c.recall(id, &project, &module, "", 50)?;
                choices.retain(|candidate| candidate.id != old);
                return Ok(Outcome::Choices(Confirmation::Replace {
                    old,
                    choices,
                    selected: None,
                }));
            }
            Self::Department(name) => {
                c.set_department(id, name.as_deref())?;
                "已更新正式部门，任职状态保持不变。".into()
            }
            Self::Tag {
                shared,
                kind,
                name,
                description,
                evidence,
            } => {
                if let Some(tag_id) = shared {
                    c.link_employee_tag_if_current(
                        id,
                        tag_id,
                        &name,
                        &description,
                        kind,
                        evidence.as_deref(),
                    )?;
                } else {
                    c.assign_tag(id, kind, &name, &description, evidence.as_deref())?;
                }
                format!("已关联「{name}」")
            }
            Self::RemoveTag(tag) => {
                c.remove_tag(id, tag)?;
                "已解除关联，共用词条仍保留。".into()
            }
            Self::Remember {
                project,
                module,
                summary,
                evidence,
            } => {
                let number = c.remember(id, &project, &module, &summary, &evidence)?;
                format!("已保存记忆 #{number}，待核实。")
            }
            Self::Verify(number) => {
                c.verify_memory(id, number)?;
                format!("记忆 #{number} 已核实。")
            }
            Self::Disable(number) => {
                c.set_memory_disabled(id, number, true)?;
                format!("记忆 #{number} 已停用，不再参与召回。")
            }
            Self::Enable(number) => {
                c.set_memory_disabled(id, number, false)?;
                format!("记忆 #{number} 已重新启用。")
            }
            Self::Forget(number) => {
                c.forget_memory(id, number)?;
                format!("已永久删除记忆 #{number}。")
            }
            Self::Archive(project) => {
                let n = c.archive_project(&project)?;
                format!("「{project}」已归档 {n} 条记忆。")
            }
            Self::Restore(project) => {
                let n = c.restore_project(&project)?;
                format!("「{project}」已恢复 {n} 条记忆。")
            }
            Self::Replace(old, new) => {
                c.supersede_memory(id, old, new)?;
                format!("记忆 #{old} 已由 #{new} 取代。")
            }
        };
        Ok(Outcome::Saved(message))
    }
}

pub(super) struct Command {
    pub employee: String,
    pub action: Action,
    pub query: Query,
}

pub(super) struct Request {
    pub window: gpui_kit::AnyWindowHandle,
    pub target: WeakEntity<Drawer>,
    pub command: Command,
}

// Each drawer has its own weak address. Serialize writes and reads across reopens:
// a second drawer can never consume results or read ahead of a previous save.
pub(super) fn start(company: DirectoryStore, cx: &mut Context<EmployeeView>) -> Sender<Request> {
    let (sender, receiver) = async_channel::bounded::<Request>(12);
    cx.spawn(async move |owner, cx| {
        while let Ok(Request {
            target,
            command,
            window,
        }) = receiver.recv().await
        {
            let db = company.clone();
            let Command {
                employee,
                action,
                query,
            } = command;
            if matches!(action, Action::Read | Action::Choices { .. }) && target.upgrade().is_none()
            {
                continue;
            }
            let close_form = matches!(
                action,
                Action::Staff(_)
                    | Action::Department(_)
                    | Action::Tag { .. }
                    | Action::Remember { .. }
            );
            let query_id = employee.clone();
            let sync = matches!(action, Action::Staff(_) | Action::Department(_));
            let (saved, snapshot, people) = cx
                .background_executor()
                .spawn(async move {
                    let saved = action.apply(&db, &employee);
                    let snapshot = Snapshot::read(&db, &employee, &query);
                    (saved, snapshot, sync.then(|| db.employees()))
                })
                .await;
            let current = if let Some(Ok(people)) = people {
                owner
                    .update(cx, |view, cx| {
                        for person in people {
                            if let Some(previous) =
                                view.employees.iter_mut().find(|p| p.id == person.id)
                            {
                                let model = previous.model.clone();
                                *previous = person;
                                previous.model = model;
                            }
                        }
                        cx.notify();
                        view.employees.iter().find(|p| p.id == query_id).cloned()
                    })
                    .ok()
                    .flatten()
            } else {
                None
            };
            let _ = window.update(cx, |_, window, cx| {
                target.update(cx, |drawer, cx| {
                    if let Some(person) = current {
                        drawer.person = person
                    }
                    drawer.busy = false;
                    if close_form && saved.is_ok() {
                        drawer.edit = None;
                    }
                    drawer.notice = match saved {
                        Ok(Outcome::Read) => None,
                        Ok(Outcome::Choices(options)) => {
                            drawer.confirmation = Some(options);
                            None
                        }
                        Ok(Outcome::Saved(message)) => Some(Ok(message)),
                        Err(reason) => Some(Err(reason)),
                    };
                    if let Some(super::Edit::Tag(form)) = &mut drawer.edit
                        && let Some(tag) = &form.shared
                        && !snapshot.as_ref().is_ok_and(|data| {
                            data.dictionary.contains(tag)
                                && !data.profile.tags.iter().any(|t| t.id == tag.id)
                        })
                    {
                        form.shared = None;
                        form.evidence.update(cx, |v, c| v.set_value("", window, c));
                        drawer.notice.get_or_insert_with(|| {
                            Err("词条或关联已变化，请重新选择并核对凭证。".into())
                        });
                    }
                    match snapshot {
                        Ok(snapshot) => drawer.data = Some(snapshot),
                        Err(reason) => {
                            drawer.data = None;
                            let prefix = match drawer.notice.take() {
                                Some(Ok(s)) | Some(Err(s)) => s,
                                None => String::new(),
                            };
                            drawer.notice = Some(Err(format!("{prefix} 无法刷新档案，{reason}")));
                        }
                    }
                    cx.notify();
                })
            });
        }
    })
    .detach();
    sender
}

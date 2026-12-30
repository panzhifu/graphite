mod confirmation;
mod controls;
mod details;
mod memories;
mod requests;
mod staff;

use super::{Employee, EmployeeView};
use async_channel::Sender;
use gpui_kit::{
    App, AppContext, Context, Entity, FocusHandle, ScrollHandle, WeakEntity, Window,
    component::input::{InputEvent, InputState},
};
use pg_employee::{
    directory::compat::{Profile, Tag},
    memory::Memory,
};

use super::store::DirectoryStore;
use requests::{Action, Command, Query, Request, Snapshot};

#[derive(Default)]
pub(super) struct Pilot {
    pub(super) store: Option<DirectoryStore>,
    queue: Option<Sender<Request>>,
    drawer: Option<Entity<Drawer>>,
}

impl Pilot {
    pub fn connect(store: DirectoryStore, cx: &mut Context<EmployeeView>) -> Self {
        Self {
            store: Some(store.clone()),
            queue: Some(requests::start(store, cx)),
            drawer: None,
        }
    }

    pub fn drawer(&self) -> Option<Entity<Drawer>> {
        self.drawer.clone()
    }

    pub fn close(&mut self) {
        self.drawer = None;
    }

    /// Refresh the open drawer's employee snapshot without opening a new one.
    pub fn sync_drawer_person(
        &mut self,
        employee: Option<&Employee>,
        cx: &mut Context<EmployeeView>,
    ) {
        let Some(person) = employee else {
            return;
        };
        if let Some(drawer) = self.drawer.as_ref() {
            let person = person.clone();
            drawer.update(cx, |drawer, cx| drawer.sync_person(person, cx));
        }
    }

    pub fn show(
        &mut self,
        employee: Option<&Employee>,
        window: &mut Window,
        cx: &mut Context<EmployeeView>,
    ) {
        let (Some(person), Some(queue)) = (employee, self.queue.as_ref()) else {
            self.close();
            return;
        };
        if self
            .drawer
            .as_ref()
            .is_some_and(|d| d.read(cx).person.id == person.id)
        {
            if let Some(drawer) = self.drawer.as_ref() {
                let person = person.clone();
                drawer.update(cx, |drawer, cx| drawer.sync_person(person, cx));
            }
            return;
        }
        let owner = cx.weak_entity();
        self.drawer =
            Some(cx.new(|cx| Drawer::new(person.clone(), owner, queue.clone(), window, cx)));
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Kind {
    Topic,
    Identity,
    Direction,
    Verified,
}

impl Kind {
    fn key(self) -> &'static str {
        match self {
            Self::Topic => "topic",
            Self::Identity => "identity",
            Self::Direction => "direction",
            Self::Verified => "verified",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Topic => "通用",
            Self::Identity => "身份",
            Self::Direction => "方向",
            Self::Verified => "已验证专长",
        }
    }
    fn from_key(key: &str) -> Self {
        match key {
            "identity" => Self::Identity,
            "verified" => Self::Verified,
            "direction" => Self::Direction,
            _ => Self::Topic,
        }
    }
}

struct TagForm {
    filter: Entity<InputState>,
    kind: Kind,
    shared: Option<Tag>,
    name: Entity<InputState>,
    description: Entity<InputState>,
    evidence: Entity<InputState>,
}

struct MemoryForm {
    project: Entity<InputState>,
    module: Entity<InputState>,
    summary: Entity<InputState>,
    evidence: Entity<InputState>,
}

enum Edit {
    Staff(staff::Form),
    Department,
    Tag(TagForm),
    Memory(MemoryForm),
}

enum Confirmation {
    Forget(i64),
    Archive(i64, String),
    Restore(i64, String),
    Replace {
        old: i64,
        choices: Vec<Memory>,
        selected: Option<i64>,
    },
}

impl Confirmation {
    fn id(&self) -> i64 {
        match self {
            Self::Forget(i)
            | Self::Archive(i, _)
            | Self::Restore(i, _)
            | Self::Replace { old: i, .. } => *i,
        }
    }
}

pub(super) struct Drawer {
    window: gpui_kit::AnyWindowHandle,
    owner: WeakEntity<EmployeeView>,
    queue: Sender<Request>,
    person: Employee,
    data: Option<Snapshot>,
    scroll: ScrollHandle,
    search: Entity<InputState>,
    query: Query,
    edit: Option<Edit>,
    confirmation: Option<Confirmation>,
    busy: bool,
    notice: Option<Result<String, String>>,
    compact: bool,
    focus: FocusHandle,
}

fn field(hint: &'static str, window: &mut Window, cx: &mut Context<Drawer>) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).placeholder(hint))
}

fn text(input: &Entity<InputState>, cx: &App) -> String {
    input.read(cx).value().trim().to_owned()
}

impl Drawer {
    fn new(
        person: Employee,
        owner: WeakEntity<EmployeeView>,
        queue: Sender<Request>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = field("搜索关键词或 #编号", window, cx);
        cx.subscribe(&search, |drawer, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                drawer.search(drawer.query.all, cx);
            }
        })
        .detach();
        let mut drawer = Self {
            window: window.window_handle(),
            owner,
            queue,
            person,
            data: None,
            scroll: ScrollHandle::new(),
            search,
            query: Query::default(),
            edit: None,
            confirmation: None,
            busy: false,
            notice: None,
            compact: false,
            focus: cx.focus_handle(),
        };
        drawer.request(Action::Read, cx);
        drawer
    }

    pub(super) fn sync_person(&mut self, person: Employee, cx: &mut Context<Self>) {
        self.person = person;
        self.request(Action::Read, cx);
        cx.notify();
    }

    fn request(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.confirmation = None;
        self.notice = None;
        let request = Request {
            window: self.window,
            command: Command {
                employee: self.person.id.clone(),
                action,
                query: self.query.clone(),
            },
            target: cx.weak_entity(),
        };
        if self.queue.try_send(request).is_err() {
            self.notice = Some(Err("试用库暂时繁忙，请稍后重试。".into()));
        } else {
            self.busy = true;
        }
        cx.notify();
    }

    fn search(&mut self, all: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let term = text(&self.search, cx);
        if term.chars().count() > 256 || term.chars().any(char::is_control) {
            self.notice = Some(Err("搜索词请使用不超过 256 字的单行文本。".into()));
            cx.notify();
            return;
        }
        if self.query.all != all
            && let Some(data) = &mut self.data
        {
            data.memories = Ok(Vec::new());
        }
        self.query = Query {
            all,
            term,
            ..Query::default()
        };
        self.request(Action::Read, cx);
    }

    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self.owner.update(cx, |view, cx| {
            view.focus.focus(window, cx);
            view.reset(cx);
        });
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirmation.take().is_none() {
            self.edit = None;
        }
        self.notice = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirmation.is_some() || self.edit.is_some() {
            self.cancel(window, cx);
        } else {
            self.dismiss(window, cx);
        }
        cx.stop_propagation();
    }

    fn edit(&mut self, edit: Edit, window: &mut Window, cx: &mut Context<Self>) {
        self.notice = None;
        self.confirmation = None;
        self.focus.focus(window, cx);
        self.edit = Some(edit);
        cx.notify();
    }
}

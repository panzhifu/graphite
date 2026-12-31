use std::{
    collections::{BTreeMap, VecDeque},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Condvar, Mutex, MutexGuard},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use super::{
    AgentInfo, AgentMessage, AgentMessageKind, AgentStatus, Collaboration, CollaborationEvent,
    LEAD, MAX_CHILDREN, MAX_DEPTH, MAX_EVENTS, MAX_MEMBERS, MAX_QUEUE, MAX_RUNS, Snapshot,
    descendant, description_valid, history, limited, name_valid, parent,
};
use crate::{
    AgentError, AgentLoop, AgentResult, CancellationToken, Session, SessionEvent, SessionId,
    TurnEndReason,
};

struct Slot {
    info: AgentInfo,
    session: Option<Session>,
    token: CancellationToken,
    inbox: Vec<AgentMessage>,
    runs: usize,
    reported: u64,
}

impl Slot {
    fn new(info: AgentInfo, session: Option<Session>, token: CancellationToken) -> Self {
        Self {
            info,
            session,
            token,
            inbox: vec![],
            runs: 0,
            reported: 0,
        }
    }

    fn admit(&mut self, session: &mut Session) {
        if !self.inbox.is_empty() {
            session.append(SessionEvent::Inbox {
                messages: std::mem::take(&mut self.inbox),
            });
        }
    }
}

struct State {
    slots: BTreeMap<String, Slot>,
    threads: Vec<JoinHandle<()>>,
    closing: bool,
    last_id: u64,
    events: VecDeque<CollaborationEvent>,
    outgoing: VecDeque<CollaborationEvent>,
    dispatching: bool,
}

impl State {
    fn record(&mut self, event: CollaborationEvent) {
        if self.events.len() == MAX_EVENTS {
            self.events.pop_front();
        }
        self.outgoing.push_back(event.clone());
        self.events.push_back(event);
    }

    fn status(&mut self, path: &str, status: AgentStatus) {
        if let Some(slot) = self.slots.get_mut(path) {
            slot.info.status = status;
            let info = slot.info.clone();
            self.record(CollaborationEvent::Status(info));
        }
    }

    fn enqueue(&mut self, from: &str, to: &str, kind: AgentMessageKind, text: &str) -> u64 {
        self.last_id += 1;
        let message = AgentMessage {
            id: self.last_id,
            from: from.into(),
            to: to.into(),
            kind,
            text: text.into(),
        };
        if let Some(slot) = self.slots.get_mut(to) {
            slot.inbox.push(message.clone());
        }
        self.record(CollaborationEvent::Message(message));
        self.last_id
    }

    fn check(&self, caller: &str) -> AgentResult<()> {
        if self.closing
            || !self.slots[caller].info.status.active()
            || self.slots[caller].token.is_cancelled()
        {
            return Err(AgentError::Cancelled);
        }
        Ok(())
    }

    fn cancel_branch(&self, path: &str) {
        for (key, slot) in &self.slots {
            if key == path || descendant(key, path) {
                slot.token.cancel();
            }
        }
    }
}

struct Tree {
    config: Collaboration,
    template: AgentLoop,
    token: CancellationToken,
    state: Mutex<State>,
    changed: Condvar,
}

/// Owns every worker handle, including workers created by other workers.
/// Closing and reserving a slot use the same mutex.
pub(crate) struct Supervisor(Arc<Tree>);

impl Supervisor {
    pub(crate) fn start(
        session: &Session,
        config: Collaboration,
        template: AgentLoop,
        token: &CancellationToken,
    ) -> AgentResult<Self> {
        history::validate_for_turn(session, &config.scope, &config.provider)?;
        let mut state = State {
            slots: BTreeMap::new(),
            threads: vec![],
            closing: false,
            last_id: 0,
            events: VecDeque::new(),
            outgoing: VecDeque::new(),
            dispatching: false,
        };
        let lead = AgentInfo {
            path: LEAD.into(),
            description: LEAD.into(),
            parent: None,
            session_id: session.id().clone(),
            status: AgentStatus::Running,
        };
        state
            .slots
            .insert(LEAD.into(), Slot::new(lead, None, token.clone()));
        if let Some(saved) = &session.collaboration {
            state.last_id = saved.last_id;
            state.events.extend(saved.events.iter().cloned());
            for info in saved.agents.iter().filter(|a| a.path != LEAD) {
                state.slots.insert(
                    info.path.clone(),
                    Slot::new(info.clone(), Some(saved.restore(info)), token.child()),
                );
            }
        }
        state.status(LEAD, AgentStatus::Running);
        let tree = Arc::new(Tree {
            config,
            template,
            token: token.clone(),
            state: Mutex::new(state),
            changed: Condvar::new(),
        });
        tree.flush();
        Ok(Self(tree))
    }

    pub(crate) fn lead(&self) -> Member {
        Member {
            tree: self.0.clone(),
            path: LEAD.into(),
        }
    }

    fn shutdown(&self) {
        let threads = {
            let mut state = self.0.lock();
            if state.closing {
                return;
            }
            state.closing = true;
            for (path, slot) in &state.slots {
                if path != LEAD {
                    slot.token.cancel();
                }
            }
            self.0.changed.notify_all();
            std::mem::take(&mut state.threads)
        };
        for handle in threads {
            let _ = handle.join();
        }
    }

    pub(crate) fn finish(self, session: &mut Session, result: &AgentResult<TurnEndReason>) {
        self.shutdown();
        let mut state = self.0.lock();
        state.status(LEAD, outcome(result).0);
        let mut histories = BTreeMap::new();
        for (path, slot) in &mut state.slots {
            if path == LEAD {
                slot.admit(session);
            } else if let Some(mut child) = slot.session.take() {
                slot.admit(&mut child);
                histories.insert(path.clone(), history::history(&child));
            }
        }
        session.collaboration = Some(Snapshot {
            root: session.id().clone(),
            scope: self.0.config.scope.clone(),
            provider: self.0.config.provider.clone(),
            agents: state.slots.values().map(|s| s.info.clone()).collect(),
            histories,
            events: state.events.iter().cloned().collect(),
            last_id: state.last_id,
        });
        drop(state);
        self.0.flush();
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn outcome(result: &AgentResult<TurnEndReason>) -> (AgentStatus, AgentMessageKind, &'static str) {
    match result {
        Ok(TurnEndReason::Completed) => {
            (AgentStatus::Idle, AgentMessageKind::Completed, "completed")
        }
        Ok(TurnEndReason::MaxSteps) => (
            AgentStatus::MaxSteps,
            AgentMessageKind::MaxSteps,
            "step limit reached",
        ),
        Ok(TurnEndReason::Stalled) => (AgentStatus::Failed, AgentMessageKind::Failed, "stalled"),
        Ok(TurnEndReason::BudgetExhausted) => (
            AgentStatus::Failed,
            AgentMessageKind::Failed,
            "budget exhausted",
        ),
        Ok(TurnEndReason::Error) => (AgentStatus::Failed, AgentMessageKind::Failed, "error"),
        Ok(TurnEndReason::ContextOverflow) => (
            AgentStatus::Failed,
            AgentMessageKind::Failed,
            "context_overflow",
        ),
        Err(AgentError::Cancelled) | Ok(TurnEndReason::Cancelled) => (
            AgentStatus::Cancelled,
            AgentMessageKind::Cancelled,
            "cancelled",
        ),
        Err(_) => (
            AgentStatus::Failed,
            AgentMessageKind::Failed,
            "child failed",
        ),
    }
}

impl Tree {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn emit(&self, event: CollaborationEvent) {
        if let Some(observer) = &self.config.observer {
            let _ = catch_unwind(AssertUnwindSafe(|| observer(event)));
        }
    }

    // Keep the durable event order for observers without calling host code
    // under the routing lock. The thread already draining also takes new work.
    fn flush(&self) {
        let mut state = self.lock();
        if state.dispatching {
            return;
        }
        state.dispatching = true;
        while let Some(event) = state.outgoing.pop_front() {
            drop(state);
            self.emit(event);
            state = self.lock();
        }
        state.dispatching = false;
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>, remaining: Duration) -> MutexGuard<'a, State> {
        // External tokens can change without a mailbox notification.
        self.changed
            .wait_timeout(state, remaining.min(Duration::from_millis(50)))
            .unwrap_or_else(|error| error.into_inner())
            .0
    }

    fn activate(self: &Arc<Self>, state: &mut State, path: &str) -> AgentResult<()> {
        let slot = state
            .slots
            .get_mut(path)
            .ok_or_else(|| invalid("unknown agent"))?;
        if slot.token.is_cancelled() {
            return Err(invalid("agent interrupted"));
        }
        if slot.info.status.active() {
            return Ok(());
        }
        if slot.runs >= MAX_RUNS || (slot.runs != 0 && slot.info.status != AgentStatus::Idle) {
            return Err(invalid("agent unavailable this turn"));
        }
        if slot.runs == 0 {
            let member = Member {
                tree: self.clone(),
                path: path.into(),
            };
            let handle = thread::Builder::new()
                .name(format!("agent-{path}"))
                .spawn(move || member.worker())?;
            state.threads.push(handle);
        }
        slot.runs += 1;
        state.status(path, AgentStatus::Running);
        Ok(())
    }
}

fn invalid(reason: &str) -> AgentError {
    AgentError::InvalidArguments(reason.into())
}

#[derive(Clone)]
pub(crate) struct Member {
    tree: Arc<Tree>,
    pub(super) path: String,
}

impl Member {
    pub(crate) fn path(&self) -> &str {
        &self.path
    }

    pub(crate) fn ancestors(&self) -> Vec<SessionId> {
        let state = self.tree.lock();
        let mut path = self.path();
        let mut ids = Vec::new();
        while path != LEAD {
            path = parent(path);
            ids.push(state.slots[path].info.session_id.clone());
        }
        ids
    }

    fn child_tools(&self) -> super::Delegated {
        let (info, lineage) = {
            let state = self.tree.lock();
            let parents = self
                .path
                .match_indices('/')
                .map(|(i, _)| &self.path[..i])
                .map(|path| state.slots[path].info.clone())
                .collect();
            (state.slots[&self.path].info.clone(), parents)
        };
        super::Delegated::new(
            &self.tree.config,
            self.tree.template.shared_tools(),
            info,
            lineage,
        )
    }

    fn permits_delivery(&self, target: &AgentInfo, text: &str) -> bool {
        let sender = self.tree.lock().slots[&self.path].info.clone();
        catch_unwind(AssertUnwindSafe(|| {
            (self.tree.config.delivery)(&sender, target, text)
        }))
        .unwrap_or(false)
    }

    pub(super) fn list(&self) -> AgentResult<Vec<AgentInfo>> {
        let state = self.tree.lock();
        state.check(&self.path)?;
        Ok(state.slots.values().map(|s| s.info.clone()).collect())
    }

    pub(super) fn spawn(
        &self,
        name: &str,
        prompt: &str,
        description: Option<&str>,
    ) -> AgentResult<(String, u64)> {
        if !name_valid(name) {
            return Err(invalid("invalid agent name"));
        }
        let description = description.unwrap_or(name);
        if !description_valid(description) {
            return Err(invalid("invalid public agent description"));
        }
        let path = if self.path == LEAD {
            name.into()
        } else {
            format!("{}/{name}", self.path)
        };
        let state = self.tree.lock();
        state.check(&self.path)?;
        let depth = path.split('/').count();
        if depth > MAX_DEPTH
            || state.slots.len() > MAX_MEMBERS
            || state
                .slots
                .values()
                .filter(|s| s.info.parent.as_ref() == Some(&self.path))
                .count()
                >= MAX_CHILDREN
        {
            return Err(invalid("agent tree limit reached"));
        }
        if state.slots.contains_key(&path) {
            return Err(invalid("duplicate agent path"));
        }
        let id = SessionId::generate();
        let session = Session::with_parent(
            id.clone(),
            state.slots[&self.path].info.session_id.clone(),
            depth as u32,
        );
        let info = AgentInfo {
            path: path.clone(),
            description: description.trim().into(),
            session_id: id,
            parent: Some(self.path.clone()),
            status: AgentStatus::Idle,
        };
        drop(state);
        if !self.permits_delivery(&info, prompt) {
            return Err(invalid("delivery denied"));
        }
        let mut state = self.tree.lock();
        state.check(&self.path)?;
        if state.slots.len() > MAX_MEMBERS || state.slots.contains_key(&path) {
            return Err(invalid("agent slot unavailable"));
        }
        state.slots.insert(
            path.clone(),
            Slot::new(info, Some(session), self.tree.token.child()),
        );
        if let Err(error) = self.tree.activate(&mut state, &path) {
            state.slots.remove(&path);
            return Err(error);
        }
        let id = state.enqueue(&self.path, &path, AgentMessageKind::Task, prompt);
        drop(state);
        self.tree.changed.notify_all();
        self.tree.flush();
        Ok((path, id))
    }

    pub(super) fn send(&self, path: &str, text: &str) -> AgentResult<u64> {
        let recipient = self
            .tree
            .lock()
            .slots
            .get(path)
            .ok_or_else(|| invalid("unknown agent"))?
            .info
            .clone();
        if !self.permits_delivery(&recipient, text) {
            return Err(invalid("delivery denied"));
        }
        let mut state = self.tree.lock();
        state.check(&self.path)?;
        if path == self.path {
            return Err(invalid("cannot message self"));
        }
        let target = state
            .slots
            .get(path)
            .ok_or_else(|| invalid("unknown agent"))?;
        if target.inbox.len() >= MAX_QUEUE {
            return Err(invalid("inbox full"));
        }
        self.tree.activate(&mut state, path)?;
        let id = state.enqueue(&self.path, path, AgentMessageKind::Message, text);
        drop(state);
        self.tree.changed.notify_all();
        self.tree.flush();
        Ok(id)
    }

    pub(super) fn interrupt(&self, path: &str) -> AgentResult<()> {
        let state = self.tree.lock();
        state.check(&self.path)?;
        if !descendant(path, &self.path)
            || !state
                .slots
                .get(path)
                .is_some_and(|s| s.info.status.active())
        {
            return Err(invalid("only active descendants can be interrupted"));
        }
        state.cancel_branch(path);
        self.tree.changed.notify_all();
        Ok(())
    }

    pub(super) fn wait_input(&self, timeout: Duration) -> AgentResult<bool> {
        let until = Instant::now() + timeout;
        let mut state = self.tree.lock();
        state.check(&self.path)?;
        state.status(&self.path, AgentStatus::Waiting);
        drop(state);
        self.tree.flush();
        let mut state = self.tree.lock();
        loop {
            state.check(&self.path)?;
            let slot = state
                .slots
                .get_mut(&self.path)
                .ok_or_else(|| invalid("unknown agent"))?;
            let last = slot.inbox.last().map_or(0, |m| m.id);
            let ready = last > slot.reported;
            let remaining = until.saturating_duration_since(Instant::now());
            if ready || remaining.is_zero() {
                if ready {
                    slot.reported = last;
                }
                state.status(&self.path, AgentStatus::Running);
                drop(state);
                self.tree.flush();
                return Ok(ready);
            }
            state = self.tree.wait(state, remaining);
        }
    }

    pub(crate) fn admit(&self, session: &mut Session) {
        if let Some(slot) = self.tree.lock().slots.get_mut(&self.path) {
            slot.admit(session);
        }
    }

    /// A text-only response is provisional while there is work below us.
    /// The lead also covers reactivated descendants of an idle parent.
    pub(crate) fn settled(&self, may_wait: bool) -> AgentResult<bool> {
        let mut state = self.tree.lock();
        loop {
            state.check(&self.path)?;
            if !state.slots[&self.path].inbox.is_empty() {
                return Ok(false);
            }
            if !state
                .slots
                .values()
                .any(|s| descendant(&s.info.path, &self.path) && s.info.status.active())
            {
                return Ok(true);
            }
            // No model step remains to process the result. Let the caller
            // finish with MaxSteps, cancel descendants and retain late mail.
            if !may_wait {
                return Ok(false);
            }
            state = self.tree.wait(state, Duration::from_millis(50));
        }
    }

    fn worker(self) {
        loop {
            let mut state = self.tree.lock();
            while !state.slots[&self.path].info.status.active() {
                if state.closing {
                    return;
                }
                state = self
                    .tree
                    .changed
                    .wait(state)
                    .unwrap_or_else(|error| error.into_inner());
            }
            let Some(slot) = state.slots.get_mut(&self.path) else {
                return;
            };
            let Some(mut session) = slot.session.take() else {
                return;
            };
            let token = slot.token.clone();
            drop(state);
            self.tree.flush();
            let start = session.len();
            let result = catch_unwind(AssertUnwindSafe(|| {
                if token.is_cancelled() {
                    return Err(AgentError::Cancelled);
                }
                let tools = self.child_tools();
                self.tree.template.clone().run_child(
                    self.clone(),
                    tools,
                    &mut session,
                    &mut |event| {
                        self.tree.emit(CollaborationEvent::Stream {
                            agent: self.path.clone(),
                            event,
                        });
                        Ok(())
                    },
                    &token,
                )
            }))
            .unwrap_or_else(|_| Err(AgentError::InvalidEvent("child panic".into())));
            self.finish(session, start, result);
        }
    }

    fn finish(&self, mut session: Session, start: usize, result: AgentResult<TurnEndReason>) {
        let answer = session
            .events()
            .skip(start)
            .filter_map(|e| match e {
                SessionEvent::Assistant { text } if !text.trim().is_empty() => {
                    Some(limited(text.trim()))
                }
                _ => None,
            })
            .last();
        let target = parent(&self.path);
        let (parent_info, lead_info) = {
            let state = self.tree.lock();
            (
                state.slots[target].info.clone(),
                state.slots[LEAD].info.clone(),
            )
        };
        let parent_allowed = answer.is_some_and(|a| self.permits_delivery(&parent_info, a));
        let lead_allowed =
            target != LEAD && answer.is_some_and(|a| self.permits_delivery(&lead_info, a));
        let mut state = self.tree.lock();
        let Some(slot) = state.slots.get_mut(&self.path) else {
            return;
        };
        let result = if slot.token.is_cancelled() {
            Err(AgentError::Cancelled)
        } else {
            result
        };
        let (mut status, mut kind, mut fallback) = outcome(&result);
        // Admission and retirement share this lock. A sender arriving after
        // the last model check either gets another run here or wakes the slot.
        if status == AgentStatus::Idle && !slot.inbox.is_empty() {
            if slot.runs < MAX_RUNS {
                slot.runs += 1;
                slot.session = Some(session);
                return;
            }
            (status, kind, fallback) = outcome(&Ok(TurnEndReason::MaxSteps));
        }
        let text = if status == AgentStatus::Idle && parent_allowed {
            answer.unwrap_or(fallback)
        } else {
            fallback
        };
        let text = text.to_owned();
        slot.admit(&mut session);
        slot.session = Some(session);
        state.status(&self.path, status);
        if status != AgentStatus::Idle {
            // An exhausted or failed parent cannot supervise an outstanding
            // request for approval or wait for another model stream.
            state.cancel_branch(&self.path);
        }
        state.enqueue(&self.path, target, kind, &text);
        // A terminal notice is not a request to start a sleeping parent.
        // Keep its copy for later and let the lead summarize the result now.
        if !state.slots[target].info.status.active() {
            state.enqueue(
                &self.path,
                LEAD,
                kind,
                if lead_allowed { &text } else { fallback },
            );
        }
        drop(state);
        self.tree.changed.notify_all();
        self.tree.flush();
    }
}

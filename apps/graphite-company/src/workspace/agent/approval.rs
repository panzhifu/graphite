//! Approval identity and payload come from the resolver, never the transcript.
use super::runtime::Event;
use async_channel::Sender;
use pg_agent_canvas_host::PortError;
use pg_agent_core::{AgentError, AgentResult, ApprovalResolver, CancellationToken};
use serde_json::Value;
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Origin {
    Main,
    Member(String),
    #[cfg(feature = "workflow")]
    Workflow(pg_workflow::RunId),
}

impl Origin {
    pub(super) fn label(&self) -> String {
        match self {
            Self::Main => "主 Agent".into(),
            Self::Member(name) => format!("子 Agent · {name}"),
            #[cfg(feature = "workflow")]
            Self::Workflow(id) => format!("工作流 · {id}"),
        }
    }
}

pub(super) struct Approval {
    pub origin: Origin,
    pub events: Sender<Event>,
    pub cancel: CancellationToken,
}

pub(super) struct Request {
    pub id: usize,
    pub origin: Origin,
    pub tool: String,
    pub arguments: Value,
    cancel: CancellationToken,
    reply: mpsc::Sender<bool>,
}

impl Request {
    pub(super) fn respond(self, allow: bool) -> Option<bool> {
        let allowed = allow && !self.cancel.is_cancelled();
        self.reply.send(allowed).ok().map(|()| allowed)
    }
}

impl ApprovalResolver for Approval {
    fn approve_for(
        &self,
        agent: &str,
        tool: &str,
        arguments: &Value,
        cancellation: &CancellationToken,
    ) -> AgentResult<bool> {
        Self {
            origin: if agent == "lead" {
                Origin::Main
            } else {
                Origin::Member(agent.into())
            },
            events: self.events.clone(),
            cancel: cancellation.clone(),
        }
        .approve(tool, arguments)
    }

    fn approve(&self, tool: &str, arguments: &Value) -> AgentResult<bool> {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(1);
        let (reply, rx) = mpsc::channel();
        let request = Request {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            origin: self.origin.clone(),
            tool: tool.into(),
            arguments: arguments.clone(),
            cancel: self.cancel.clone(),
            reply,
        };
        let result = round_trip(&self.events, &self.cancel, Event::Ask(request), rx);
        if self.cancel.is_cancelled() {
            // A full channel already has an event that will prune the queue.
            let _ = self.events.try_send(Event::PruneApprovals);
            return Err(AgentError::Cancelled);
        }
        Ok(result?)
    }
}

// The token has no wakeup hook. Bound both waits so an interrupted member
// can exit even if the UI has stopped draining events or retained its reply.
pub(super) fn round_trip<T>(
    events: &Sender<Event>,
    cancel: &CancellationToken,
    mut event: Event,
    rx: mpsc::Receiver<T>,
) -> Result<T, PortError> {
    const INTERVAL: Duration = Duration::from_millis(50);
    loop {
        if cancel.is_cancelled() {
            return Err(PortError::Closed);
        }
        match events.try_send(event) {
            Ok(()) => break,
            Err(async_channel::TrySendError::Closed(_)) => return Err(PortError::Closed),
            Err(async_channel::TrySendError::Full(pending)) => {
                event = pending;
                std::thread::sleep(INTERVAL);
            }
        }
    }
    loop {
        match rx.recv_timeout(INTERVAL) {
            Ok(value) => return Ok(value),
            Err(mpsc::RecvTimeoutError::Timeout)
                if !cancel.is_cancelled() && !events.is_closed() => {}
            Err(_) => return Err(PortError::Closed),
        }
    }
}

/// A fresh token identifies each turn, history load or settings operation.
#[derive(Default)]
pub(super) struct Activity {
    current: Option<CancellationToken>,
    pending: VecDeque<Request>,
}

impl Activity {
    pub(super) fn begin(&mut self) -> CancellationToken {
        self.stop();
        let token = CancellationToken::default();
        self.current = Some(token.clone());
        token
    }

    pub(super) fn is_active(&self) -> bool {
        self.current.is_some()
    }

    pub(super) fn token(&self) -> Option<&CancellationToken> {
        self.current.as_ref()
    }

    pub(super) fn accepts(&self, token: &CancellationToken) -> bool {
        self.current.as_ref() == Some(token) && !token.is_cancelled()
    }

    pub(super) fn stop(&mut self) {
        if let Some(token) = self.current.take() {
            token.cancel();
        }
        for request in self.pending.drain(..) {
            request.respond(false);
        }
    }

    pub(super) fn enqueue(&mut self, request: Request) {
        if self.is_active() && !request.cancel.is_cancelled() {
            self.pending.push_back(request);
        } else {
            request.respond(false);
        }
    }

    pub(super) fn prune(&mut self) {
        self.pending
            .retain(|request| !request.cancel.is_cancelled());
    }

    pub(super) fn front(&self) -> Option<&Request> {
        self.pending.front()
    }

    pub(super) fn len(&self) -> usize {
        self.pending.len()
    }

    pub(super) fn resolve(&mut self, id: usize, allow: bool) -> Option<bool> {
        self.prune();
        // A click from the previous frame must never approve its successor.
        if self.front()?.id != id {
            return None;
        }
        self.pending.pop_front()?.respond(allow)
    }
}

impl Drop for Activity {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests;

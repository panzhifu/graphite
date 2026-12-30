use super::runtime::Event;
use async_channel::{Sender, TrySendError};
use pg_agent_canvas_host::PortError;
use pg_agent_core::{
    AgentError, AgentInfo, AgentMessage, AgentMessageKind, AgentResult, AgentStatus,
    AgentStreamEvent, CancellationToken, CollaborationEvent, Session, SessionEvent,
};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

/// Both forms of delegation are explicit, single-turn choices.
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Mode {
    #[default]
    Single,
    Delegate,
    Collaborate,
}

impl Mode {
    pub(super) fn toggle(&mut self, choice: Self, online: bool) {
        if choice == Self::Collaborate && !online {
            return;
        }
        *self = if *self == choice {
            Self::Single
        } else {
            choice
        };
    }

    pub(super) fn prefix(self) -> &'static str {
        match self {
            Self::Single => "",
            Self::Delegate => "委派子 Agent · ",
            Self::Collaborate => "多 Agent 协作 · ",
        }
    }
}

/// Only live previews may be skipped. The request/reply and completion
/// paths are separate, and the final session rebuilds the durable transcript.
#[derive(Clone)]
pub(super) struct LiveSender {
    events: Sender<Event>,
    cancel: CancellationToken,
    skipped: Arc<AtomicBool>,
}

impl LiveSender {
    pub(super) fn new(events: Sender<Event>, cancel: CancellationToken) -> Self {
        Self {
            events,
            cancel,
            skipped: Arc::default(),
        }
    }

    pub(super) fn send(&self, event: CollaborationEvent) -> AgentResult<()> {
        if self.cancel.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        // Leave room for approval requests, messages and terminal notices
        // when several members are streaming text at once.
        if matches!(
            event,
            CollaborationEvent::Stream {
                event: AgentStreamEvent::TextDelta(_),
                ..
            }
        ) && self
            .events
            .capacity()
            .is_some_and(|cap| cap > 2 && self.events.len() >= cap - 2)
            && !self.events.is_closed()
        {
            self.skipped.store(true, Ordering::Relaxed);
            return Ok(());
        }
        let skipped = self.skipped.swap(false, Ordering::Relaxed);
        match self
            .events
            .try_send(Event::Collaboration { event, skipped })
        {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => {
                self.skipped.store(true, Ordering::Relaxed);
                Ok(())
            }
            Err(TrySendError::Closed(_)) => Err(PortError::Closed.into()),
        }
    }
}

fn label(path: &str) -> &str {
    if path == "lead" { "主 Agent" } else { path }
}

fn member_line(info: &AgentInfo) -> String {
    let status = match info.status {
        AgentStatus::Running => "执行中",
        AgentStatus::Waiting => "等待消息",
        AgentStatus::Idle => "空闲",
        AgentStatus::Failed => "失败",
        AgentStatus::Cancelled => "已取消",
        AgentStatus::MaxSteps => "达到步数上限",
    };
    let mut line = format!("{} · {status}", label(&info.path));
    if info.path != info.description {
        line.push_str(&format!(" · {}", info.description));
    }
    line
}

fn message_line(message: &AgentMessage) -> String {
    let kind = match message.kind {
        AgentMessageKind::Task => "任务",
        AgentMessageKind::Message => "消息",
        AgentMessageKind::Completed => "完成",
        AgentMessageKind::Failed => "失败",
        AgentMessageKind::Cancelled => "已取消",
        AgentMessageKind::MaxSteps => "达到步数上限",
    };
    format!(
        "{kind} · {} → {}\n{}",
        label(&message.from),
        label(&message.to),
        message.text
    )
}

/// A member owns its own output line until its next tool call or turn end.
#[derive(Default)]
pub(super) struct Streams(HashMap<String, usize>);

impl Streams {
    pub(super) fn push(
        &mut self,
        lines: &mut Vec<String>,
        event: CollaborationEvent,
        skipped: bool,
    ) {
        if skipped {
            self.0.clear();
            lines.push("部分实时输出已省略，结束后将显示会话记录。".into());
        }
        match event {
            CollaborationEvent::Status(info) => {
                self.0.remove(&info.path);
                lines.push(format!("状态 · {}", member_line(&info)));
            }
            CollaborationEvent::Message(message) => lines.push(message_line(&message)),
            CollaborationEvent::Stream { agent, event } => {
                if !matches!(
                    event,
                    AgentStreamEvent::TextDelta(_) | AgentStreamEvent::ReasoningDelta(_)
                ) {
                    self.0.remove(&agent);
                }
                match event {
                    AgentStreamEvent::TextDelta(text) => {
                        let index = self.0.entry(agent.clone()).or_insert_with(|| {
                            lines.push(format!("{} · ", label(&agent)));
                            lines.len() - 1
                        });
                        lines[*index].push_str(&text);
                    }
                    AgentStreamEvent::ToolCall { name, arguments } => {
                        lines.push(format!("{} · 工具 · {name}\n{arguments}", label(&agent)));
                        if name == "canvas.undo" {
                            lines.push("将撤销当前画布最近一步，可能包含你的编辑。".into());
                        }
                    }
                    AgentStreamEvent::ToolProgress { name, progress } => {
                        lines.push(format!(
                            "{} · 工具进度 · {name} · {}",
                            label(&agent),
                            progress.render_text()
                        ));
                    }
                    AgentStreamEvent::ToolResult { name, ok, output } => {
                        let status = if ok { "成功" } else { "失败" };
                        let summary = output
                            .lines()
                            .next()
                            .unwrap_or("")
                            .chars()
                            .take(160)
                            .collect::<String>();
                        lines.push(format!(
                            "{} · 工具结果 · {name} · {status} · {summary}",
                            label(&agent)
                        ));
                    }
                    AgentStreamEvent::WorkflowEvent { run_id, event } => {
                        lines.push(format!("{} · 工作流 · {run_id} · {event}", label(&agent)));
                    }
                    AgentStreamEvent::ReasoningDelta(_)
                    | AgentStreamEvent::InterjectionsDelivered { .. }
                    | AgentStreamEvent::TurnEnd(_) => {}
                }
            }
        }
    }
}

/// History is display-only. The supervisor starts only on a new, explicitly
/// collaborative turn. Older lead inbox entries can outlive the event ring.
pub(super) fn history(session: &Session) -> Vec<String> {
    let mut lines = Vec::new();
    let mut seen = HashSet::new();
    let mut summary = None;
    for event in session.events() {
        match event {
            SessionEvent::User { .. }
            | SessionEvent::UserWithImages { .. }
            | SessionEvent::ToolCall { .. } => summary = None,
            SessionEvent::Assistant { .. } => summary = Some(lines.len()),
            _ => {}
        }
        lines.push(match event {
            SessionEvent::User { text } => format!("你 · {text}"),
            SessionEvent::UserWithImages { text, images } => {
                format!("你 · {text} [{} 张图片]", images.len())
            }
            SessionEvent::Assistant { text } => format!("Agent · {text}"),
            SessionEvent::ToolCall {
                name, arguments, ..
            } => format!("工具 · {name} {arguments}"),
            SessionEvent::ToolResult { output, ok, .. } => {
                format!("{} · {output}", if *ok { "结果" } else { "工具失败" })
            }
            SessionEvent::TurnEnd { reason } if reason == "max_steps" => {
                "已达到本轮步数上限".into()
            }
            SessionEvent::Inbox { messages } => {
                for message in messages {
                    seen.insert(message.id);
                    lines.push(message_line(message));
                }
                continue;
            }
            _ => continue,
        });
    }
    if !session.agents().is_empty() {
        // Keep the latest answer visible when the panel scrolls to the bottom.
        let tail = summary.map(|index| lines.split_off(index));
        let mut others = session
            .collaboration_events()
            .iter()
            .filter_map(|event| match event {
                CollaborationEvent::Message(m) if !seen.contains(&m.id) => Some(message_line(m)),
                _ => None,
            })
            .peekable();
        if others.peek().is_some() {
            lines.push("协作消息 · 最近的派发与成员通信".into());
            lines.extend(others);
        }
        lines.push(format!(
            "成员目录 · {} 位（含主 Agent）",
            session.agents().len()
        ));
        lines.extend(session.agents().iter().map(member_line));
        lines.extend(tail.into_iter().flatten());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn delta(agent: &str, text: &str) -> CollaborationEvent {
        CollaborationEvent::Stream {
            agent: agent.into(),
            event: AgentStreamEvent::TextDelta(text.into()),
        }
    }

    #[test]
    fn modes_are_exclusive_online_only_for_collaboration_and_reset_on_send() {
        let mut mode = Mode::default();
        assert_eq!(mode, Mode::Single);
        mode.toggle(Mode::Collaborate, false);
        assert_eq!(mode, Mode::Single);
        mode.toggle(Mode::Delegate, false);
        assert_eq!(mode, Mode::Delegate);
        mode.toggle(Mode::Collaborate, true);
        assert_eq!(mode, Mode::Collaborate);
        mode.toggle(Mode::Delegate, true);
        assert_eq!(mode, Mode::Delegate);
        mode.toggle(Mode::Delegate, true);
        assert_eq!(mode, Mode::Single);
        mode.toggle(Mode::Collaborate, true);
        assert_eq!(std::mem::take(&mut mode), Mode::Collaborate);
        assert_eq!(mode, Mode::Single);
    }

    #[test]
    fn interleaved_deltas_and_long_messages_keep_separate_authors() {
        let mut streams = Streams::default();
        let mut lines = Vec::new();
        let text = "📐画布".repeat(500);
        streams.push(&mut lines, delta("lead", "主"), false);
        streams.push(&mut lines, delta("a", "甲"), false);
        streams.push(&mut lines, delta("b/check", "乙"), false);
        streams.push(
            &mut lines,
            CollaborationEvent::Message(AgentMessage {
                id: 1,
                from: "a".into(),
                to: "b/check".into(),
                kind: AgentMessageKind::Message,
                text: text.clone(),
            }),
            false,
        );
        streams.push(&mut lines, delta("a", "一"), false);
        streams.push(&mut lines, delta("lead", "二"), false);
        streams.push(&mut lines, delta("b/check", "三"), false);
        assert_eq!(
            &lines[..3],
            ["主 Agent · 主二", "a · 甲一", "b/check · 乙三"]
        );
        assert_eq!(lines[3], format!("消息 · a → b/check\n{text}"));
    }

    #[test]
    fn saturated_observer_never_waits_and_marks_a_gap_before_resuming() {
        let (tx, rx) = async_channel::bounded(1);
        let cancel = CancellationToken::default();
        let live = LiveSender::new(tx, cancel.clone());
        live.send(delta("a", "前")).unwrap();
        live.send(delta("a", "丢弃")).unwrap();
        let mut streams = Streams::default();
        let mut lines = Vec::new();
        for text in ["后", "续"] {
            let Event::Collaboration { event, skipped } = rx.try_recv().unwrap() else {
                panic!()
            };
            streams.push(&mut lines, event, skipped);
            live.send(delta("a", text)).unwrap();
        }
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], "a · 前");
        assert!(lines[1].contains("省略"));
        assert_eq!(lines[2], "a · 后");
        drop(rx);
        assert!(live.send(delta("a", "关闭")).is_err());
        cancel.cancel();
        assert!(matches!(
            live.send(delta("a", "迟到")),
            Err(AgentError::Cancelled)
        ));
    }
}

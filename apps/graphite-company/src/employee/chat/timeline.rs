//! Unified conversation timeline: direct user/assistant messages merged with
//! persisted employee-to-employee messages in chronological order.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use crate::company_workbench::message_bus::MessageRecord;
use gpui_kit::SharedString;

use super::approval::{ChatMessage, ChatToolCall, Role};
use super::images::ChatImage;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TimelineRole {
    Operator,
    Assistant,
    Peer,
}

#[derive(Clone)]
pub(super) struct TimelineEntry {
    pub(super) role: TimelineRole,
    pub(super) sender_name: String,
    pub(super) recipient_name: Option<String>,
    pub(super) reply_to_name: Option<String>,
    pub(super) text: SharedString,
    pub(super) reasoning: SharedString,
    pub(super) images: Vec<ChatImage>,
    pub(super) tools: Vec<ChatToolCall>,
    pub(super) skills: Vec<super::approval::ChatSkillInvocation>,
    pub(super) status: Option<String>,
    pub(super) task_id: Option<String>,
    pub(super) task_title: Option<String>,
    pub(super) task_status: Option<String>,
    pub(super) can_cancel: bool,
    pub(super) streaming: bool,
}

pub(super) fn roster_name(roster: &HashMap<String, String>, employee_id: &str) -> String {
    roster
        .get(employee_id)
        .cloned()
        .unwrap_or_else(|| employee_id.to_owned())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TimelineKey {
    target_id: String,
    target_name: String,
    messages_len: usize,
    last_message_len: usize,
    last_text_len: usize,
    last_reasoning_len: usize,
    last_tools_len: usize,
    last_tool_status: u8,
    last_tool_progress_len: usize,
    last_tool_output_len: usize,
    streaming: bool,
    entries_hash: u64,
    roster_hash: u64,
}

impl TimelineKey {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        messages: &[ChatMessage],
        records: &[MessageRecord],
        target_id: &str,
        target_name: &str,
        streaming: bool,
        roster_hash: u64,
    ) -> Self {
        let last = messages.last();
        let last_tool = last.and_then(|message| message.tools.last());
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for record in records {
            record.message_id.hash(&mut hasher);
            record.created_at.hash(&mut hasher);
            record.sender_employee_id.hash(&mut hasher);
            record.reply_to_sender_id.hash(&mut hasher);
            record.body.len().hash(&mut hasher);
            record.task_id.hash(&mut hasher);
            record.task_title.hash(&mut hasher);
            record.task_status.hash(&mut hasher);
            record.deliveries.len().hash(&mut hasher);
            for delivery in &record.deliveries {
                delivery.recipient_employee_id.hash(&mut hasher);
                delivery.status.hash(&mut hasher);
                delivery
                    .error
                    .as_deref()
                    .unwrap_or_default()
                    .hash(&mut hasher);
            }
        }
        Self {
            target_id: target_id.to_owned(),
            target_name: target_name.to_owned(),
            messages_len: messages.len(),
            last_message_len: last.map_or(0, |message| message.text.len()),
            last_text_len: last.map_or(0, |message| message.text.len()),
            last_reasoning_len: last.map_or(0, |message| message.reasoning.len()),
            last_tools_len: last.map_or(0, |message| message.tools.len()),
            last_tool_status: last_tool.map_or(0, |tool| match tool.status {
                super::approval::ToolCallStatus::Running => 1,
                super::approval::ToolCallStatus::Succeeded => 2,
                super::approval::ToolCallStatus::Failed => 3,
            }),
            last_tool_progress_len: last_tool.map_or(0, |tool| tool.progress.len()),
            last_tool_output_len: last_tool.map_or(0, |tool| tool.output.len()),
            streaming,
            entries_hash: hasher.finish(),
            roster_hash,
        }
    }
}

pub(super) fn build_timeline(
    messages: &[ChatMessage],
    records: &[MessageRecord],
    target_id: &str,
    target_name: &str,
    roster: &HashMap<String, String>,
    streaming: bool,
) -> Vec<TimelineEntry> {
    let mut entries: Vec<(i64, i64, TimelineEntry)> = Vec::new();
    let last_assistant = messages
        .iter()
        .rposition(|message| message.role == Role::Assistant);
    for (index, message) in messages.iter().enumerate() {
        let at = message.at.unwrap_or(0);
        match message.role {
            Role::User => entries.push((
                at,
                index as i64,
                TimelineEntry {
                    role: TimelineRole::Operator,
                    sender_name: "你".into(),
                    recipient_name: Some(target_name.to_owned()),
                    reply_to_name: None,
                    text: SharedString::from(message.text.clone()),
                    reasoning: SharedString::default(),
                    images: message.images.clone(),
                    tools: Vec::new(),
                    skills: message.skills.clone(),
                    status: None,
                    task_id: None,
                    task_title: None,
                    task_status: None,
                    can_cancel: false,
                    streaming: false,
                },
            )),
            Role::Assistant => entries.push((
                at,
                index as i64,
                TimelineEntry {
                    role: TimelineRole::Assistant,
                    sender_name: roster_name(roster, target_id),
                    recipient_name: None,
                    reply_to_name: Some("你".into()),
                    text: SharedString::from(message.text.clone()),
                    reasoning: SharedString::from(message.reasoning.clone()),
                    images: Vec::new(),
                    tools: message.tools.clone(),
                    skills: Vec::new(),
                    status: None,
                    task_id: None,
                    task_title: None,
                    task_status: None,
                    can_cancel: false,
                    streaming: streaming && last_assistant == Some(index),
                },
            )),
            // Peer messages are rendered from MessageBus records instead so
            // session replay and persistent bus records never duplicate.
            Role::Peer => {}
        }
    }
    for record in records {
        let sender_name = roster_name(roster, &record.sender_employee_id);
        let viewing_recipient = record
            .deliveries
            .iter()
            .find(|delivery| delivery.recipient_employee_id == target_id);
        let delivery = viewing_recipient.or_else(|| record.deliveries.first());
        let status = delivery.map(|delivery| delivery.status.clone());
        let can_cancel = viewing_recipient.is_some_and(|delivery| delivery.status == "processing");
        let recipient_name = if record.sender_employee_id == target_id {
            let names: Vec<String> = record
                .deliveries
                .iter()
                .take(3)
                .map(|delivery| roster_name(roster, &delivery.recipient_employee_id))
                .collect();
            if names.is_empty() {
                None
            } else {
                let extra = record.deliveries.len().saturating_sub(names.len());
                let mut joined = names.join("、");
                if extra > 0 {
                    joined.push_str(&format!(" 等 {extra} 人"));
                }
                Some(joined)
            }
        } else {
            None
        };
        let reply_to_name = record
            .reply_to_sender_id
            .as_deref()
            .map(|id| roster_name(roster, id));
        let role = if record.sender_employee_id == target_id {
            TimelineRole::Assistant
        } else {
            TimelineRole::Peer
        };
        entries.push((
            record.created_at,
            record.message_id,
            TimelineEntry {
                role,
                sender_name,
                recipient_name,
                reply_to_name,
                text: SharedString::from(record.body.clone()),
                reasoning: SharedString::default(),
                images: Vec::new(),
                tools: Vec::new(),
                skills: Vec::new(),
                status,
                task_id: record.task_id.clone(),
                task_title: record.task_title.clone(),
                task_status: record.task_status.clone(),
                can_cancel,
                streaming: false,
            },
        ));
    }
    entries.sort_by_key(|(at, order, _)| (*at, *order));
    entries.into_iter().map(|(_, _, entry)| entry).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_workbench::message_bus::DeliveryRecord;

    fn roster() -> HashMap<String, String> {
        HashMap::from([
            ("GH-0000".to_owned(), "总控（GH-0000）".to_owned()),
            ("GH-0001".to_owned(), "甲（GH-0001）".to_owned()),
        ])
    }

    fn direct(role: Role, text: &str, at: i64) -> ChatMessage {
        ChatMessage {
            role,
            text: text.into(),
            reasoning: String::new(),
            images: Vec::new(),
            peer_from: None,
            tools: Vec::new(),
            skills: Vec::new(),
            at: Some(at),
            pending: false,
        }
    }

    fn record(
        id: i64,
        sender: &str,
        recipient: &str,
        body: &str,
        at: i64,
        reply_to: Option<i64>,
        reply_sender: Option<&str>,
    ) -> MessageRecord {
        MessageRecord {
            message_id: id,
            thread_id: 1,
            reply_to_id: reply_to,
            reply_to_sender_id: reply_sender.map(str::to_owned),
            sender_employee_id: sender.into(),
            body: body.into(),
            task_id: None,
            task_title: None,
            task_status: None,
            created_at: at,
            deliveries: vec![DeliveryRecord {
                recipient_employee_id: recipient.into(),
                status: "delivered".into(),
                error: None,
                created_at: at,
                delivered_at: Some(at),
                completed_at: Some(at),
            }],
        }
    }

    #[test]
    fn merges_direct_and_bus_messages_by_time_and_skips_session_peer() {
        let messages = vec![
            direct(Role::User, "你好", 10),
            direct(Role::Peer, "来自会话内的重复同事消息", 11),
            direct(Role::Assistant, "你好！", 12),
        ];
        let records = vec![record(5, "GH-0001", "GH-0000", "新消息", 11, None, None)];
        let timeline = build_timeline(&messages, &records, "GH-0000", "总控", &roster(), true);
        assert_eq!(timeline.len(), 3);
        let senders: Vec<&str> = timeline
            .iter()
            .map(|entry| entry.sender_name.as_str())
            .collect();
        assert_eq!(senders, vec!["你", "甲（GH-0001）", "总控（GH-0000）"]);
        assert_eq!(timeline[0].role, TimelineRole::Operator);
        assert_eq!(timeline[1].role, TimelineRole::Peer);
        assert_eq!(timeline[2].role, TimelineRole::Assistant);
        assert_eq!(timeline[2].reply_to_name.as_deref(), Some("你"));
        assert!(timeline[2].streaming);
    }

    #[test]
    fn reply_entries_report_reply_target_and_cancelability() {
        let records = [
            record(7, "GH-0000", "GH-0001", "请查一下", 20, None, None),
            record(
                8,
                "GH-0001",
                "GH-0000",
                "已完成",
                21,
                Some(7),
                Some("GH-0000"),
            ),
        ];
        let mut newer = records[0].clone();
        newer.message_id = 9;
        newer.body = "处理中".into();
        newer.deliveries[0].status = "processing".into();
        let timeline = build_timeline(
            &[],
            &[records[0].clone(), records[1].clone(), newer],
            "GH-0001",
            "甲",
            &roster(),
            false,
        );
        assert_eq!(timeline.len(), 3);
        let reply = timeline
            .iter()
            .find(|entry| entry.reply_to_name.is_some())
            .unwrap();
        assert_eq!(reply.reply_to_name.as_deref(), Some("总控（GH-0000）"));
        assert_eq!(reply.role, TimelineRole::Assistant);
        let processing = timeline
            .iter()
            .find(|entry| entry.status.as_deref() == Some("processing"))
            .unwrap();
        assert_eq!(processing.status.as_deref(), Some("processing"));
        assert!(processing.can_cancel);
    }

    #[test]
    fn task_reference_fields_are_propagated_to_timeline_entries() {
        let mut rec = record(11, "GH-0000", "GH-0001", "请处理任务", 30, None, None);
        rec.task_id = Some("task-123".into());
        rec.task_title = Some("日语学习任务".into());
        rec.task_status = Some("Ready".into());
        let timeline = build_timeline(&[], &[rec], "GH-0001", "甲", &roster(), false);
        assert_eq!(timeline[0].task_id.as_deref(), Some("task-123"));
        assert_eq!(timeline[0].task_title.as_deref(), Some("日语学习任务"));
        assert_eq!(timeline[0].task_status.as_deref(), Some("Ready"));
    }
}

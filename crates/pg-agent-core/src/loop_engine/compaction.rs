//! Adaptive context compaction and overflow retry helpers for AgentLoop.

use super::*;

impl AgentLoop {
    pub(super) fn pressure_tokens(&self, session: &Session, spec: &crate::ContextSpec) -> usize {
        let records: Vec<_> = session.records().collect();
        if let Some(index) = records
            .iter()
            .rposition(|record| matches!(record.event, SessionEvent::Usage { .. }))
        {
            let compacted = records[index + 1..]
                .iter()
                .any(|record| matches!(record.event, SessionEvent::Compaction { .. }));
            if !compacted && let SessionEvent::Usage { input_tokens, .. } = records[index].event {
                let delta: usize = records[index + 1..]
                    .iter()
                    .map(|record| crate::token_meter::event_delta_tokens(&record.event))
                    .sum();
                return input_tokens.saturating_add(delta);
            }
        }
        let messages = crate::context::compress_session_with_spec_mode(
            session,
            spec,
            &self.system_prompt,
            self.model.supports_remote_compaction(),
        );
        let tools = self.tools.specs();
        let breakdown = crate::token_meter::request_breakdown(&messages, &tools);
        breakdown
            .system_tokens
            .saturating_add(breakdown.tools_tokens)
            .saturating_add(breakdown.message_tokens)
    }

    pub(super) fn compact_if_needed(
        &self,
        session: &mut Session,
        spec: &crate::ContextSpec,
        cancellation: &CancellationToken,
        force: bool,
    ) -> AgentResult<u64> {
        if self.member.is_some() || (!spec.auto && !force) {
            return Ok(0);
        }
        let projected = self.pressure_tokens(session, spec);
        if !force && projected <= spec.threshold_tokens {
            return Ok(0);
        }
        let Some((first_kept_seq, older)) =
            crate::context::prepare_compaction(session, spec.retain_tokens)
        else {
            return Ok(0);
        };
        if older.is_empty() {
            return Ok(0);
        }
        if cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let previous = crate::context::latest_compaction_summary(session);
        if self.model.supports_remote_compaction() {
            let request = self.build_request(session)?;
            match self.model.remote_compact(&request) {
                Ok(response) => {
                    let summary = self.deterministic_summary(&older, previous.as_deref());
                    let tokens_used = response.usage.as_ref().map_or(0, TokenUsage::total);
                    session.append(SessionEvent::Compaction {
                        summary,
                        first_kept_seq,
                        tokens_before: projected,
                        remote: Some(response.compaction),
                    });
                    return Ok(tokens_used);
                }
                Err(error) => {
                    log::warn!(
                        target: "agent.compaction",
                        "remote compaction failed; falling back to local summary: {error}"
                    );
                }
            }
        }
        let (summary, tokens_used) = if self.two_pass_compaction && older.len() > 2 {
            self.two_pass_summary(&older, previous.as_deref())
        } else {
            self.single_pass_summary(&older, previous.as_deref())
        };
        if cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        session.append(SessionEvent::Compaction {
            summary,
            first_kept_seq,
            tokens_before: projected,
            remote: None,
        });
        Ok(tokens_used)
    }

    fn summarize_request(&self, prompt: String) -> (String, u64) {
        let request = ModelRequest {
            messages: vec![Message::User { text: prompt }],
            tools: Vec::new(),
        };
        match self.model.complete(&request) {
            Ok(response) => {
                let tokens_used = response.usage.as_ref().map_or(0, TokenUsage::total);
                let text = response
                    .actions
                    .into_iter()
                    .filter_map(|action| match action {
                        ModelAction::Text(text) => Some(text),
                        ModelAction::ToolCall { .. } => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
                    .trim()
                    .to_owned();
                (text, tokens_used)
            }
            Err(error) => {
                log::warn!(target: "agent.compaction", "summary request failed: {error}");
                (String::new(), 0)
            }
        }
    }

    fn deterministic_summary(&self, events: &[&SessionEvent], previous: Option<&str>) -> String {
        let body = crate::context::summarize_events(events);
        match previous
            .map(str::trim)
            .filter(|summary| !summary.is_empty())
        {
            Some(previous) => format!("{previous}\n\n{body}"),
            None => body,
        }
    }

    fn single_pass_summary(
        &self,
        events: &[&SessionEvent],
        previous: Option<&str>,
    ) -> (String, u64) {
        let conversation = crate::context::serialize_for_summary(events);
        let previous_section = previous
            .map(str::trim)
            .filter(|summary| !summary.is_empty())
            .map(|summary| format!("# Previous checkpoint summary\n{summary}\n\n"))
            .unwrap_or_default();
        let (summary, tokens_used) = self.summarize_request(format!(
            "{previous_section}# Conversation\n{conversation}\n\n# Instructions\n{COMPACTION_INSTRUCTION}"
        ));
        if summary.is_empty() {
            (self.deterministic_summary(events, previous), tokens_used)
        } else {
            (summary, tokens_used)
        }
    }

    fn two_pass_summary(&self, events: &[&SessionEvent], previous: Option<&str>) -> (String, u64) {
        let weights: Vec<u64> = events
            .iter()
            .map(|event| crate::token_meter::event_delta_tokens(event) as u64)
            .collect();
        let total: u64 = weights.iter().sum::<u64>().max(1);
        let target = total * 95 / 100;
        let mut accumulated = 0u64;
        let mut split = 0usize;
        for (index, weight) in weights.iter().enumerate() {
            accumulated = accumulated.saturating_add(*weight);
            if accumulated >= target {
                split = index + 1;
                break;
            }
        }
        split = crate::context::snap_split_to_tool_boundaries(events, split);
        if split == 0 || split >= events.len() {
            return self.single_pass_summary(events, previous);
        }
        let prefix = &events[..split];
        let tail = &events[split..];
        let (note1, note_tokens) = self.single_pass_summary(prefix, previous);
        let trimmed_note: String = note1.chars().take(60_000).collect();
        let tail_text = crate::context::serialize_for_summary(tail);
        let (summary, tail_tokens) = self.summarize_request(format!(
            "# Earlier checkpoint note\n{trimmed_note}\n\n# Recent tail\n{tail_text}\n\n# Instructions\n{COMPACTION_INSTRUCTION}"
        ));
        let tokens_used = note_tokens.saturating_add(tail_tokens);
        if summary.is_empty() {
            (self.deterministic_summary(events, previous), tokens_used)
        } else {
            (summary, tokens_used)
        }
    }
}

pub(super) fn is_context_overflow_error(error: &AgentError) -> bool {
    let text = match error {
        AgentError::Http(message)
        | AgentError::InvalidEvent(message)
        | AgentError::InvalidArguments(message) => message.to_lowercase(),
        _ => return false,
    };
    [
        "context_length_exceeded",
        "context length",
        "maximum context",
        "too many tokens",
        "request_too_large",
        "prompt is too long",
        "context window",
    ]
    .iter()
    .any(|needle| text.contains(needle))
}

impl AgentLoop {
    pub(super) fn build_request(&self, session: &Session) -> AgentResult<ModelRequest> {
        let tools: Vec<_> = self
            .tools
            .specs()
            .into_iter()
            .filter(|spec| {
                self.permission.decide(spec.risk) != PermissionDecision::Deny
                    && self.tools.risk(&spec.name) == Some(spec.risk)
            })
            .collect();
        let mut messages = if let Some(spec) = self.context_spec {
            crate::context::compress_session_with_spec_mode(
                session,
                &spec,
                &self.system_prompt,
                self.model.supports_remote_compaction(),
            )
        } else {
            crate::context::compress_session(session, self.context_budget, &self.system_prompt)
        };
        let knowledge_context = if let Some(knowledge) = &self.knowledge {
            let ancestors = match &self.member {
                Some(member) => member.ancestors(),
                None => session.header.parent_session.iter().cloned().collect(),
            };
            let query = messages
                .iter()
                .rev()
                .find_map(|message| match message {
                    Message::User { text } | Message::UserWithImages { text, .. } => {
                        Some(text.as_str())
                    }
                    _ => None,
                })
                .unwrap_or_default();
            if ancestors.len() == session.header.delegation_depth as usize {
                knowledge.context(
                    session.id(),
                    &ancestors,
                    &tools,
                    self.context_budget.max_chars / 2,
                    query,
                )?
            } else {
                None
            }
        } else {
            None
        };
        if !self.turn_images.is_empty()
            && let Some(index) = messages.iter().rposition(|message| {
                matches!(
                    message,
                    Message::User { .. } | Message::UserWithImages { .. }
                )
            })
        {
            match &mut messages[index] {
                Message::User { text } => {
                    let text = text.clone();
                    messages[index] = Message::UserWithImages {
                        text,
                        images: self.turn_images.clone(),
                    };
                }
                Message::UserWithImages { images, .. } => {
                    images.extend(self.turn_images.iter().cloned());
                }
                _ => {}
            }
        }
        if let Some(text) = knowledge_context {
            if let Some(index) = messages.iter().rposition(|message| {
                matches!(
                    message,
                    Message::User { .. } | Message::UserWithImages { .. }
                )
            }) {
                messages.insert(index + 1, Message::User { text });
            } else {
                messages.push(Message::User { text });
            }
        }
        Ok(ModelRequest { messages, tools })
    }
}

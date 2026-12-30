use super::*;

impl Panel {
    pub(super) fn store(&self) -> SessionStore {
        SessionStore::new(
            pg_config::FileConfigStore::default_directory()
                .join("agent-sessions")
                .join(self.document.to_string())
                .join(
                    self.config
                        .as_ref()
                        .map(|config| config.provider.clone())
                        .unwrap_or_else(|| "unconfigured".into()),
                ),
        )
    }

    pub(super) fn replay(&mut self) {
        self.lines = self
            .session
            .events()
            .filter_map(|event| {
                Some(match event {
                    SessionEvent::User { text } => format!("你 · {text}"),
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
                    _ => return None,
                })
            })
            .collect();
        self.scroll.scroll_to_bottom();
    }
}

impl Workspace {
    pub(super) fn restore_agent(
        &mut self,
        id: Option<SessionId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = &mut self.agent else { return };
        panel.reset_tool_form(&self.config.ai.permission_mode, window, cx);
        let store = panel.store();
        panel.task_state = AgentTaskState::Running;
        panel.delegate = false;
        panel.lines.clear();
        panel.task = Some(cx.spawn(async move |weak, cx| {
            let restored = cx
                .background_executor()
                .spawn(async move {
                    let ids = store.recent_ids()?;
                    let session = id
                        .as_ref()
                        .or(ids.first())
                        .map(|id| store.read(id))
                        .transpose();
                    Ok::<_, pg_agent_core::AgentError>((ids, session))
                })
                .await;
            let _ = weak.update(cx, |w, cx| {
                let Some(panel) = &mut w.agent else { return };
                panel.task_state = AgentTaskState::Idle;
                panel.history.clear();
                panel.session = Session::new(SessionId::generate());
                match restored.and_then(|(ids, res)| {
                    panel.history = ids;
                    res
                }) {
                    Ok(Some(session)) => {
                        panel.session = session;
                        panel.replay();
                    }
                    Ok(None) => {}
                    Err(e) => panel.lines.push(format!("会话恢复失败 · {e}")),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn agent_controls(&self, panel: &Panel, cx: &Context<Self>) -> AnyElement {
        let pos = panel.history.iter().position(|id| id == panel.session.id());
        let older = panel.history.get(pos.map_or(0, |i| i + 1)).cloned();
        let newer = pos
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| panel.history.get(i))
            .cloned();
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new("agent-new")
                            .label("新会话")
                            .on_click(cx.listener(|w, _, window, cx| {
                                if let Some(p) = &mut w.agent {
                                    p.session = Session::new(SessionId::generate());
                                    p.lines.clear();
                                    p.delegate = false;
                                    p.reset_tool_form(&w.config.ai.permission_mode, window, cx);
                                    cx.notify();
                                }
                            })),
                    )
                    .when_some(older, |v, id| {
                        v.child(
                            Button::new("agent-older")
                                .label("更早")
                                .on_click(cx.listener(move |w, _, window, cx| {
                                    w.restore_agent(Some(id.clone()), window, cx)
                                })),
                        )
                    })
                    .when_some(newer, |v, id| {
                        v.child(
                            Button::new("agent-newer")
                                .label("更新")
                                .on_click(cx.listener(move |w, _, window, cx| {
                                    w.restore_agent(Some(id.clone()), window, cx)
                                })),
                        )
                    })
                    .child(format!(
                        "{} / {}",
                        pos.map_or(0, |i| i + 1),
                        panel.history.len()
                    )),
            )
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new("agent-settings")
                            .label("API 设置")
                            .on_click(cx.listener(|w, _, window, cx| {
                                if let Some(p) = &mut w.agent {
                                    let provider = w.config.ai.provider.clone();
                                    let placeholder = format!("{provider} API Key");
                                    let key = cx.new(|cx| {
                                        InputState::new(window, cx)
                                            .masked(true)
                                            .placeholder(placeholder)
                                    });
                                    key.focus_handle(cx).focus(window, cx);
                                    p.settings = Some(key);
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        Button::new("agent-delegate")
                            .label(if panel.delegate {
                                "取消委派"
                            } else {
                                "委派子 Agent"
                            })
                            .on_click(cx.listener(|w, _, _, cx| {
                                if let Some(p) = &mut w.agent {
                                    p.delegate = !p.delegate;
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn agent_settings(
        &self,
        _panel: &Panel,
        key: &Entity<InputState>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let save = Button::new("agent-save")
            .primary()
            .label("保存并联网")
            .on_click(cx.listener(|w, _, window, cx| w.agent_key(KeyAction::Save, window, cx)));
        let use_saved = Button::new("agent-use")
            .label("使用已存密钥联网")
            .on_click(cx.listener(|w, _, window, cx| w.agent_key(KeyAction::Use, window, cx)));
        let delete = Button::new("agent-delete")
            .label("删除密钥")
            .on_click(cx.listener(|w, _, window, cx| w.agent_key(KeyAction::Delete, window, cx)));
        let back = Button::new("agent-back")
            .label("返回")
            .on_click(cx.listener(|w, _, window, cx| {
                if let Some(p) = &mut w.agent {
                    p.settings = None;
                    p.input.focus_handle(cx).focus(window, cx);
                    cx.notify();
                }
            }));
        let provider = self.config.ai.provider.clone();
        let needs_key = pg_config::ai_requires_api_key(&provider, &self.config.ai.base_url);
        v_flex().absolute().top(px(48.)).right_2().w(px(420.)).occlude()
            .bg(cx.theme().background).border_1().border_color(cx.theme().border)
            .rounded_lg().shadow_lg().p_3().gap_3().text_sm()
            .on_key_down(|_,_,cx|cx.stop_propagation())
            .child(format!("{} · {}", provider, self.config.ai.model))
            .child(format!("密钥保存在系统凭据管理器。联网发送时，当前联网会话及审批通过的工具结果会发给 {provider}，可能产生费用。"))
            .child("会话明文保存在本机，按画布和模式分开。")
            .when(needs_key, |v| v.child(Input::new(key)))
            .when(needs_key, |v| v.child(h_flex().gap_2().child(save).child(use_saved)))
            .child(
                h_flex()
                    .gap_2()
                    .when(needs_key, |row| row.child(delete))
                    .child(back),
            )
            .into_any_element()
    }

    fn agent_mode(&mut self, key: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = &mut self.agent else { return };
        panel.settings = None;
        let provider = self.config.ai.provider.clone();
        let needs_key = pg_config::ai_requires_api_key(&provider, &self.config.ai.base_url);
        panel.config = Some(ModelProviderConfig {
            provider,
            api: self.config.ai.api.clone(),
            api_key: if needs_key { key } else { None },
            base_url: self.config.ai.base_url.clone(),
            model: self.config.ai.model.clone(),
            reasoning_effort: self.config.ai.reasoning_effort_value().map(str::to_owned),
        });
        self.restore_agent(None, window, cx);
    }

    fn agent_key(&mut self, action: KeyAction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = &mut self.agent else { return };
        let Some(field) = panel.settings.take() else {
            return;
        };
        let window_handle = window.window_handle();
        let provider = self.config.ai.provider.clone();
        let credential_key = ai_credential_key(&provider);
        let job = match action {
            KeyAction::Save => {
                let value = field.read(cx).value().trim().to_string();
                if value.is_empty() || !value.bytes().all(|c| c.is_ascii_graphic()) {
                    panel.lines.push(crate::i18n::error_message(
                        pg_error::ErrorCode::InvalidCredential,
                    ));
                    cx.notify();
                    return;
                }
                let task = cx.write_credentials(&credential_key, &provider, value.as_bytes());
                cx.background_executor().spawn(async move {
                    task.await.map(|_| Some(value)).map_err(|_| {
                        pg_error::AppError::new(
                            pg_error::ErrorCode::CredentialFailed,
                            "saving credential failed",
                        )
                    })
                })
            }
            KeyAction::Use => {
                let task = cx.read_credentials(&credential_key);
                cx.background_executor().spawn(async move {
                    let credential = task.await.map_err(|_| {
                        pg_error::AppError::new(
                            pg_error::ErrorCode::CredentialFailed,
                            "reading credential failed",
                        )
                    })?;
                    credential
                        .and_then(|(_, data)| String::from_utf8(data).ok())
                        .filter(|s| !s.is_empty())
                        .map(Some)
                        .ok_or_else(|| {
                            pg_error::AppError::new(
                                pg_error::ErrorCode::InvalidCredential,
                                "credential is not saved",
                            )
                        })
                })
            }
            KeyAction::Delete => {
                let task = cx.delete_credentials(&credential_key);
                cx.background_executor().spawn(async move {
                    task.await.map(|_| None).map_err(|_| {
                        pg_error::AppError::new(
                            pg_error::ErrorCode::CredentialFailed,
                            "deleting credential failed",
                        )
                    })
                })
            }
        };
        panel.task_state = AgentTaskState::Running;
        panel.task = Some(cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = cx.update_window(window_handle, |_, window, app| {
                let _ = weak.update(app, |w, cx| match result {
                    Ok(key) => w.agent_mode(key, window, cx),
                    Err(error) => {
                        if let Some(p) = &mut w.agent {
                            p.finish(crate::ui_error::UiError::from(error).message());
                            p.scroll.scroll_to_bottom();
                            cx.notify();
                        }
                    }
                });
            });
        }));
        cx.notify();
    }
}

enum KeyAction {
    Save,
    Use,
    Delete,
}

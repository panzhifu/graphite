use std::{
    cell::Cell,
    collections::VecDeque,
    rc::Rc,
    sync::{Arc, Mutex},
    time::Duration,
};

use gpui_kit::component::input::{InputState, TextareaState};
use gpui_kit::*;
use pg_agent_core::{
    AgentLoop, AgentStreamEvent, DeepSeekAdapter, DeepSeekConfig, Session, SessionId, ToolRegistry,
};
use pg_config::{AppConfig, ConfigStore, Unsaved};
use pg_i18n::{TextKey, text};
use pg_shortcuts::{MovementKeys, RunAgent, ToggleSettings};

use crate::app_state::{AGENT_MAX_STEPS, AppState, agent_status_text};
use crate::file_dock::FileDock;
use crate::runtime_state::RuntimeState;
use crate::settings_view::SettingsPage;
use crate::theme;
use crate::workspace::DocumentState;

impl AppState {
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        config: AppConfig,
        config_store: Arc<ConfigStore>,
    ) -> Self {
        let language = config.language;
        let agent_status = agent_status_text(language, &config.agent_model);
        let agent_prompt = cx.new(|cx| TextareaState::new(window, cx).rows(2).auto_grow(2, 5));
        let settings_model_input =
            cx.new(|cx| InputState::new(window, cx).default_value(config.agent_model.clone()));
        let file_dock = cx.new(|cx| FileDock::new(window, cx));
        let initial_root = std::env::current_dir().unwrap_or_default();
        file_dock.update(cx, |dock, cx| dock.set_root(&initial_root, cx));

        let mut runtime = RuntimeState::new();
        let runtime_document_id = runtime.create_document(config.history_limit);
        runtime.bind_document(1, runtime_document_id);
        let first_doc = DocumentState::new(1, language);

        Self {
            focus_handle: cx.focus_handle(),
            config,
            config_store,
            movement_keys: MovementKeys::new(),
            documents: vec![first_doc],
            active_tab: 0,
            next_tab_id: 2,
            agent_prompt,
            agent_output: String::new(),
            agent_status,
            agent_running: false,
            agent_session: Session::new(SessionId::generate()),
            file_dock,
            settings_open: false,
            settings_page: SettingsPage::General,
            settings_model_input,
            runtime,
            canvas_bounds: Rc::new(Cell::new(None)),
        }
    }

    pub(crate) fn active_doc(&self) -> &DocumentState {
        &self.documents[self.active_tab]
    }

    pub(crate) fn active_doc_mut(&mut self) -> &mut DocumentState {
        &mut self.documents[self.active_tab]
    }

    pub(crate) fn persist_config(&self, change: Unsaved, cx: &mut Context<Self>) {
        let store = self.config_store.clone();
        cx.background_spawn(async move {
            if let Err(error) = store.save(&change) {
                log::warn!("failed to save settings: {error}");
            }
        })
        .detach();
    }

    pub(crate) fn toggle_settings_action(
        &mut self,
        _: &ToggleSettings,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_open = !self.settings_open;
        cx.notify();
    }

    pub(crate) fn close_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_open = false;
        cx.notify();
    }

    pub(crate) fn select_settings_page(&mut self, page: SettingsPage, cx: &mut Context<Self>) {
        self.settings_page = page;
        cx.notify();
    }

    pub(crate) fn toggle_autosave(&mut self, cx: &mut Context<Self>) {
        self.config.autosave = !self.config.autosave;
        let autosave = self.config.autosave;
        let change = self
            .config_store
            .change(move |config| config.autosave = autosave);
        self.persist_config(change, cx);
        cx.notify();
    }

    pub(crate) fn adjust_speed(&mut self, delta: f32, cx: &mut Context<Self>) {
        self.config.wasd_speed = (self.config.wasd_speed + delta).clamp(1.0, 120.0);
        let speed = self.config.wasd_speed;
        let change = self
            .config_store
            .change(move |config| config.wasd_speed = speed);
        self.persist_config(change, cx);
        cx.notify();
    }

    pub(crate) fn adjust_history_limit(&mut self, delta: i32, cx: &mut Context<Self>) {
        let next = self.config.history_limit as i32 + delta;
        self.config.history_limit = next.clamp(10, 2000) as usize;
        let limit = self.config.history_limit;
        let change = self
            .config_store
            .change(move |config| config.history_limit = limit);
        self.persist_config(change, cx);
        cx.notify();
    }

    pub(crate) fn settings_toggle_theme(
        &mut self,
        _: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_theme(window, cx);
    }

    pub(crate) fn settings_toggle_language(
        &mut self,
        _: &ClickEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_language(cx);
    }

    pub(crate) fn save_agent_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.settings_model_input.read(cx).value().to_string();
        let model = model.trim().to_string();
        if model.is_empty() {
            return;
        }
        self.config.agent_model = model.clone();
        self.agent_status = agent_status_text(self.config.language, &self.config.agent_model);
        self.settings_model_input.update(cx, |input, cx| {
            input.set_value(model.clone(), window, cx);
        });
        let change = self
            .config_store
            .change(move |config| config.agent_model = model.clone());
        self.persist_config(change, cx);
        cx.notify();
    }

    pub(crate) fn reset_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.config = AppConfig::default();
        theme::apply(self.config.theme, Some(window), cx);
        theme::apply_locale(self.config.language);
        self.agent_status = agent_status_text(self.config.language, &self.config.agent_model);
        let untitled: SharedString = text(self.config.language, TextKey::Untitled).into();
        for doc in &mut self.documents {
            if doc.current_path.is_none() {
                doc.title = untitled.clone();
            }
        }
        let model = self.config.agent_model.clone();
        self.settings_model_input.update(cx, |input, cx| {
            input.set_value(model.clone(), window, cx);
        });
        let defaults = self.config.clone();
        let change = self
            .config_store
            .change(move |config| *config = defaults.clone());
        self.persist_config(change, cx);
        cx.notify();
    }

    pub(crate) fn create_deepseek_adapter(&self) -> Result<DeepSeekAdapter, String> {
        let api_key = std::env::var("DEEPSEEK_API_KEY")
            .map_err(|_| "DEEPSEEK_API_KEY is not set".to_string())?;
        if api_key.trim().is_empty() {
            return Err("DEEPSEEK_API_KEY is empty".into());
        }

        let config = DeepSeekConfig {
            api_key,
            base_url: std::env::var("DEEPSEEK_BASE_URL")
                .unwrap_or_else(|_| "https://api.deepseek.com".into()),
            model: self.config.agent_model.clone(),
        };
        config.validate().map_err(|error| error.to_string())?;
        Ok(DeepSeekAdapter::new(config))
    }

    pub(crate) fn run_agent_action(
        &mut self,
        _: &RunAgent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt = self.agent_prompt.read(cx).value().to_string();
        self.run_agent(prompt, cx);
    }

    pub(crate) fn run_agent_click(
        &mut self,
        _: &ClickEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt = self.agent_prompt.read(cx).value().to_string();
        self.run_agent(prompt, cx);
    }

    pub(crate) fn clear_agent_click(
        &mut self,
        _: &ClickEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.agent_output.clear();
        cx.notify();
    }

    pub(crate) fn run_agent(&mut self, prompt: String, cx: &mut Context<Self>) {
        let prompt = prompt.trim().to_string();
        if prompt.is_empty() || self.agent_running {
            return;
        }

        let adapter = match self.create_deepseek_adapter() {
            Ok(adapter) => adapter,
            Err(error) => {
                self.agent_output.push_str(&format!("[agent] {error}\n"));
                self.trim_agent_output();
                cx.notify();
                return;
            }
        };

        self.agent_running = true;
        self.agent_output.push_str(&format!("> {prompt}\n"));

        let events = Arc::new(Mutex::new(VecDeque::<AgentStreamEvent>::new()));
        let finished = Arc::new(Mutex::new(None::<String>));
        let session_slot = Arc::new(Mutex::new(None::<Session>));
        let session =
            std::mem::replace(&mut self.agent_session, Session::new(SessionId::generate()));

        let background_events = Arc::clone(&events);
        let background_finished = Arc::clone(&finished);
        let background_session = Arc::clone(&session_slot);
        let loop_engine = AgentLoop::new(Box::new(adapter), ToolRegistry::new(), AGENT_MAX_STEPS)
            .with_system_prompt("You are a helpful assistant for a node graph editor.");

        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .spawn(async move {
                    let mut active_session = session;
                    let outcome = match loop_engine.run_turn_stream(
                        &mut active_session,
                        prompt,
                        &mut |event| {
                            if let Ok(mut queue) = background_events.lock() {
                                queue.push_back(event);
                            }
                            Ok(())
                        },
                    ) {
                        Ok(_) => String::new(),
                        Err(error) => format!("\n[error: {error}]\n"),
                    };

                    if let Ok(mut slot) = background_session.lock() {
                        *slot = Some(active_session);
                    }
                    if let Ok(mut done) = background_finished.lock() {
                        *done = Some(outcome);
                    }
                })
                .detach();

            loop {
                let batch: Vec<AgentStreamEvent> = events
                    .lock()
                    .map(|mut queue| queue.drain(..).collect())
                    .unwrap_or_default();
                let done = finished.lock().map(|slot| slot.is_some()).unwrap_or(false);
                let (final_session, final_outcome) = if done {
                    (
                        session_slot.lock().ok().and_then(|mut slot| slot.take()),
                        finished.lock().ok().and_then(|mut done| done.take()),
                    )
                } else {
                    (None, None)
                };

                if !batch.is_empty() || done {
                    let _ = this.update(cx, |state, cx| {
                        for event in batch {
                            state.apply_agent_event(event);
                        }
                        if done {
                            state.agent_running = false;
                            if let Some(session) = final_session {
                                state.agent_session = session;
                            }
                            if let Some(outcome) = final_outcome
                                && !outcome.is_empty()
                            {
                                state.agent_output.push_str(&outcome);
                            }
                            state.trim_agent_output();
                        }
                        cx.notify();
                    });
                }

                if done {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
            }
        })
        .detach();

        cx.notify();
    }

    pub(crate) fn apply_agent_event(&mut self, event: AgentStreamEvent) {
        match event {
            AgentStreamEvent::TextDelta(text) => self.agent_output.push_str(&text),
            AgentStreamEvent::ToolCall { name, arguments } => {
                self.agent_output
                    .push_str(&format!("\n[tool {name}] {arguments}\n"));
            }
            AgentStreamEvent::TurnEnd(reason) => {
                self.agent_output
                    .push_str(&format!("\n[end: {reason:?}]\n"));
            }
        }
    }
}

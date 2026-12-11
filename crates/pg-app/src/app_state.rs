use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::*;
use pg_agent_core::{
    AgentLoop, AgentStreamEvent, DeepSeekAdapter, DeepSeekConfig, Session, SessionId, ToolRegistry,
};
use pg_config::{AppConfig, ConfigStore, Theme, Unsaved};
use pg_geometry::{Point2D, Size2D, Vector2D};
use pg_history::GraphChange;
use pg_i18n::{Language, TextKey, text};
use pg_log::safe_path;
use pg_model::{DEFAULT_NODE_SIZE, EdgeKind, Node, NodeId, NodeTypeId, TextPayload};
use pg_shortcuts::{
    AddNode, CancelInteraction, CloseTab, CreateChildNode, CreateSiblingNode, DeleteSelection,
    EditNode, MovementKeys, NewTab, NextTab, OpenProject, PreviousTab, Redo, ResetCamera, RunAgent,
    SaveProject, SaveProjectAs, ToggleLanguage, ToggleSettings, ToggleTheme, Undo, ZoomToFit,
};
use pg_storage::{CameraState, load_project, save_project};

use crate::file_dock::FileDock;
use crate::input::pointer_position;
use crate::settings_view::SettingsPage;
use crate::theme;
use crate::workspace::{DocumentState, EdgeDraft, TabId, TextEdit};

const ARROW_MOVE_STEP: f32 = 16.0;
const AGENT_MAX_STEPS: usize = 8;
const AGENT_OUTPUT_LIMIT: usize = 12_000;

pub(crate) struct AppState {
    pub(crate) focus_handle: FocusHandle,
    pub(crate) config: AppConfig,
    pub(crate) config_store: Arc<ConfigStore>,
    pub(crate) movement_keys: MovementKeys,
    pub(crate) documents: Vec<DocumentState>,
    pub(crate) active_tab: usize,
    pub(crate) next_tab_id: TabId,
    pub(crate) agent_prompt: Entity<TextareaState>,
    pub(crate) agent_output: String,
    pub(crate) agent_status: String,
    pub(crate) agent_running: bool,
    pub(crate) agent_session: Session,
    pub(crate) file_dock: Entity<FileDock>,
    pub(crate) settings_open: bool,
    pub(crate) settings_page: SettingsPage,
    pub(crate) settings_model_input: Entity<InputState>,
}

fn child_node_position(parent: &Node, child_index: usize) -> Point2D {
    let gap_x = 80.0;
    let step_y = parent.size.height + 24.0;

    Point2D::new(
        parent.position.x + parent.size.width + gap_x,
        parent.position.y + child_index as f32 * step_y,
    )
}

fn text_display_width(text: &str) -> usize {
    text.chars()
        .map(|ch| if ch.is_ascii() { 1 } else { 2 })
        .sum()
}

fn agent_status_text(language: Language, model: &str) -> String {
    let ready = std::env::var("DEEPSEEK_API_KEY")
        .map(|key| !key.trim().is_empty())
        .unwrap_or(false);

    match (language, ready) {
        (Language::ZhCn, true) => format!("DeepSeek · {model} · 已就绪"),
        (Language::ZhCn, false) => format!("DeepSeek · {model} · 未设置 DEEPSEEK_API_KEY"),
        (Language::EnUs, true) => format!("DeepSeek · {model} · ready"),
        (Language::EnUs, false) => format!("DeepSeek · {model} · DEEPSEEK_API_KEY not set"),
    }
}

fn text_node_size(text: &str) -> Size2D {
    let lines: Vec<&str> = text.split('\n').collect();
    let max_width = lines
        .iter()
        .map(|line| text_display_width(line))
        .max()
        .unwrap_or(0);

    let width = (max_width as f32 * 8.0 + 28.0).clamp(DEFAULT_NODE_SIZE.width, 520.0);
    let height = (lines.len() as f32 * 22.0 + 16.0).clamp(DEFAULT_NODE_SIZE.height, 280.0);

    Size2D::new(width, height)
}

impl AppState {
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        config: AppConfig,
        config_store: Arc<ConfigStore>,
    ) -> Self {
        let history_limit = config.history_limit;
        let language = config.language;
        let agent_status = agent_status_text(language, &config.agent_model);
        let agent_prompt = cx.new(|cx| TextareaState::new(window, cx).rows(2).auto_grow(2, 5));
        let settings_model_input =
            cx.new(|cx| InputState::new(window, cx).default_value(config.agent_model.clone()));
        let file_dock = cx.new(|cx| FileDock::new(window, cx));
        let initial_root = std::env::current_dir().unwrap_or_default();
        file_dock.update(cx, |dock, cx| dock.set_root(&initial_root, cx));

        Self {
            focus_handle: cx.focus_handle(),
            config,
            config_store,
            movement_keys: MovementKeys::new(),
            documents: vec![DocumentState::new(1, language, history_limit)],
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
        }
    }

    pub(crate) fn active_doc(&self) -> &DocumentState {
        &self.documents[self.active_tab]
    }

    pub(crate) fn active_doc_mut(&mut self) -> &mut DocumentState {
        &mut self.documents[self.active_tab]
    }

    fn persist_config(&self, change: Unsaved, cx: &mut Context<Self>) {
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

    fn create_deepseek_adapter(&self) -> Result<DeepSeekAdapter, String> {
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

    fn run_agent(&mut self, prompt: String, cx: &mut Context<Self>) {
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

    fn apply_agent_event(&mut self, event: AgentStreamEvent) {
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

    fn trim_agent_output(&mut self) {
        if self.agent_output.len() <= AGENT_OUTPUT_LIMIT {
            return;
        }

        let mut start = self.agent_output.len() - AGENT_OUTPUT_LIMIT;
        while start < self.agent_output.len() && !self.agent_output.is_char_boundary(start) {
            start += 1;
        }
        self.agent_output = self.agent_output[start..].to_string();
    }

    pub(crate) fn world_position(&self, screen: Point<Pixels>) -> Point2D {
        self.active_doc()
            .camera
            .view_to_world(pointer_position(screen))
    }

    fn mark_dirty(&mut self) {
        self.active_doc_mut().mark_dirty();
    }

    pub(crate) fn add_node_at(&mut self, world_position: Point2D) -> NodeId {
        let label = format!("新想法 {}", self.active_doc().graph.node_count() + 1);
        let id = self.active_doc_mut().graph.add_node(
            NodeTypeId::text(),
            world_position,
            DEFAULT_NODE_SIZE,
            TextPayload::new(label).to_value(),
        );
        if let Some(node) = self.active_doc().graph.node(id).cloned() {
            self.active_doc_mut()
                .history
                .push(GraphChange::AddNode { node });
        }
        self.active_doc_mut().selected_node = Some(id);
        self.mark_dirty();
        id
    }

    pub(crate) fn add_node_action(&mut self, _: &AddNode, _: &mut Window, cx: &mut Context<Self>) {
        let viewport = self.active_doc().camera.viewport_size();
        let center = self
            .active_doc()
            .camera
            .view_to_world(Point2D::new(viewport.width * 0.5, viewport.height * 0.5));
        self.add_node_at(center);
        cx.notify();
    }

    pub(crate) fn create_child_node_action(
        &mut self,
        _: &CreateChildNode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_doc().editing_node.is_some() {
            return;
        }

        let child_id = if let Some(parent_id) = self.active_doc().selected_node
            && let Some(parent) = self.active_doc().graph.node(parent_id).cloned()
        {
            let child_index = self
                .active_doc()
                .graph
                .edges()
                .filter(|edge| edge.from == parent_id)
                .count();
            let position = child_node_position(&parent, child_index);
            let child_id = self.add_node_at(position);

            if let Ok(edge_id) =
                self.active_doc_mut()
                    .graph
                    .add_edge(parent_id, child_id, EdgeKind::Line)
                && let Some(edge) = self.active_doc().graph.edge(edge_id).cloned()
            {
                self.active_doc_mut()
                    .history
                    .push(GraphChange::AddEdge { edge });
                self.mark_dirty();
            }

            child_id
        } else {
            let viewport = self.active_doc().camera.viewport_size();
            let center = self
                .active_doc()
                .camera
                .view_to_world(Point2D::new(viewport.width * 0.5, viewport.height * 0.5));
            self.add_node_at(center)
        };

        self.active_doc_mut().selected_node = Some(child_id);
        self.begin_text_edit(child_id, window, cx);
        cx.notify();
    }

    pub(crate) fn create_sibling_node_action(
        &mut self,
        _: &CreateSiblingNode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_doc().editing_node.is_some() {
            return;
        }

        let sibling_id = if let Some(selected_id) = self.active_doc().selected_node
            && let Some(selected_node) = self.active_doc().graph.node(selected_id).cloned()
        {
            let parent_id = self
                .active_doc()
                .graph
                .edges()
                .filter(|edge| edge.to == selected_id)
                .min_by_key(|edge| edge.id)
                .map(|edge| edge.from);

            if let Some(parent_id) = parent_id
                && let Some(parent) = self.active_doc().graph.node(parent_id).cloned()
            {
                let child_index = self
                    .active_doc()
                    .graph
                    .edges()
                    .filter(|edge| edge.from == parent_id)
                    .count();
                let position = child_node_position(&parent, child_index);
                let sibling_id = self.add_node_at(position);

                if let Ok(edge_id) =
                    self.active_doc_mut()
                        .graph
                        .add_edge(parent_id, sibling_id, EdgeKind::Line)
                    && let Some(edge) = self.active_doc().graph.edge(edge_id).cloned()
                {
                    self.active_doc_mut()
                        .history
                        .push(GraphChange::AddEdge { edge });
                    self.mark_dirty();
                }

                sibling_id
            } else {
                let position = Point2D::new(
                    selected_node.position.x,
                    selected_node.position.y + selected_node.size.height + 24.0,
                );
                self.add_node_at(position)
            }
        } else {
            let viewport = self.active_doc().camera.viewport_size();
            let center = self
                .active_doc()
                .camera
                .view_to_world(Point2D::new(viewport.width * 0.5, viewport.height * 0.5));
            self.add_node_at(center)
        };

        self.active_doc_mut().selected_node = Some(sibling_id);
        self.begin_text_edit(sibling_id, window, cx);
        cx.notify();
    }

    pub(crate) fn edit_node_action(
        &mut self,
        _: &EditNode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_doc().editing_node.is_some() {
            return;
        }

        let Some(id) = self.active_doc().selected_node else {
            return;
        };

        self.begin_text_edit(id, window, cx);
    }

    pub(crate) fn begin_text_edit(
        &mut self,
        id: NodeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_doc().editing_node.is_some() {
            return;
        }

        let Some(node) = self.active_doc().graph.node(id) else {
            return;
        };
        let value = TextPayload::from_node(node)
            .map(|payload| payload.text)
            .unwrap_or_default();
        let original_size = node.size;

        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .default_value(value)
                .submit_on_enter(true)
        });
        let events =
            cx.subscribe_in(
                &input,
                window,
                move |this, input, event, window, cx| match event {
                    InputEvent::PressEnter { .. } | InputEvent::Blur => {
                        let value = input.read(cx).value().to_string();
                        this.commit_text_edit(id, value, window, cx);
                    }
                    InputEvent::Change => {
                        let value = input.read(cx).value().to_string();
                        let _ = this
                            .active_doc_mut()
                            .graph
                            .resize_node(id, text_node_size(&value));
                        this.mark_dirty();
                        cx.notify();
                    }
                    InputEvent::Focus => {}
                },
            );

        let focus_handle = input.read(cx).focus_handle(cx);
        window.focus(&focus_handle, cx);
        input.update(cx, |state, state_cx| state.select_all(window, state_cx));

        self.active_doc_mut().editing_node = Some(TextEdit {
            node_id: id,
            input,
            original_size,
            _events: events,
        });
        cx.notify();
    }

    pub(crate) fn commit_text_edit(
        &mut self,
        id: NodeId,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let original_size = self
            .active_doc()
            .editing_node
            .as_ref()
            .map(|edit| edit.original_size);
        let Some(original_size) = original_size else {
            return;
        };
        if self
            .active_doc()
            .editing_node
            .as_ref()
            .is_some_and(|edit| edit.node_id != id)
        {
            return;
        }

        let from_payload = self
            .active_doc()
            .graph
            .node(id)
            .and_then(TextPayload::from_node)
            .map(TextPayload::to_value);
        let to_payload = TextPayload::new(text.clone()).to_value();
        let to_size = self
            .active_doc()
            .graph
            .node(id)
            .map(|node| node.size)
            .unwrap_or(original_size);

        let _ = self
            .active_doc_mut()
            .graph
            .set_node_payload(id, to_payload.clone());
        if let Some(from_payload) = from_payload
            && (from_payload != to_payload || original_size != to_size)
        {
            self.active_doc_mut()
                .history
                .push(GraphChange::EditPayload {
                    id,
                    from: from_payload,
                    to: to_payload,
                    from_size: original_size,
                    to_size,
                });
            self.mark_dirty();
        }

        self.active_doc_mut().editing_node = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn commit_active_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, value)) = self
            .active_doc()
            .editing_node
            .as_ref()
            .map(|edit| (edit.node_id, edit.input.read(cx).value().to_string()))
        else {
            return;
        };
        self.commit_text_edit(id, value, window, cx);
    }

    pub(crate) fn delete_node_at(&mut self, world_position: Point2D) -> bool {
        let Some(id) = self.active_doc().graph.node_at(world_position) else {
            return false;
        };

        if let Some(change) = GraphChange::remove_node(&mut self.active_doc_mut().graph, id) {
            self.active_doc_mut().history.push(change);
            self.mark_dirty();
        }

        let doc = self.active_doc_mut();
        if doc.selected_node == Some(id) {
            doc.selected_node = None;
        }
        if doc.dragging_node.map(|(node_id, _)| node_id) == Some(id) {
            doc.dragging_node = None;
        }
        if doc.editing_node.as_ref().map(|edit| edit.node_id) == Some(id) {
            doc.editing_node = None;
        }
        if doc.edge_draft.as_ref().map(|draft| draft.from) == Some(id) {
            doc.edge_draft = None;
        }

        true
    }

    pub(crate) fn delete_selected_node_action(
        &mut self,
        _: &DeleteSelection,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.active_doc().selected_node else {
            return;
        };

        let pos = self.active_doc().graph.node(id).map(|node| node.position);
        if let Some(pos) = pos {
            self.delete_node_at(pos);
            cx.notify();
        }
    }

    pub(crate) fn start_edge_draft(&mut self, from: NodeId, end: Point2D) {
        let doc = self.active_doc_mut();
        doc.selected_node = Some(from);
        doc.dragging_node = None;
        doc.edge_draft = Some(EdgeDraft { from, end });
    }

    pub(crate) fn update_edge_draft(&mut self, end: Point2D) {
        if let Some(draft) = &mut self.active_doc_mut().edge_draft {
            draft.end = end;
        }
    }

    pub(crate) fn finish_edge_draft(&mut self, end: Point2D) -> bool {
        let draft = self.active_doc_mut().edge_draft.take();
        let Some(draft) = draft else {
            return false;
        };

        let Some(target) = self.active_doc().graph.node_at(end) else {
            return false;
        };
        if target == draft.from {
            return false;
        }

        if let Ok(edge_id) =
            self.active_doc_mut()
                .graph
                .add_edge(draft.from, target, EdgeKind::Line)
            && let Some(edge) = self.active_doc().graph.edge(edge_id).cloned()
        {
            self.active_doc_mut()
                .history
                .push(GraphChange::AddEdge { edge });
            self.mark_dirty();
        }
        self.active_doc_mut().selected_node = Some(target);
        true
    }

    pub(crate) fn begin_node_drag(&mut self, id: NodeId, world_position: Point2D) {
        let doc = self.active_doc_mut();
        doc.selected_node = Some(id);
        let node_position = doc.graph.node(id).unwrap().position;
        doc.pending_move = Some((id, node_position));
        doc.dragging_node = Some((id, node_position - world_position));
    }

    pub(crate) fn finish_node_drag(&mut self) {
        let doc = self.active_doc_mut();
        doc.dragging_node = None;
        let pending = doc.pending_move.take();

        if let Some((id, from)) = pending
            && let Some(node) = self.active_doc().graph.node(id)
        {
            let to = node.position;
            if from != to {
                self.active_doc_mut()
                    .history
                    .push(GraphChange::MoveNode { id, from, to });
                self.mark_dirty();
            }
        }
    }

    pub(crate) fn begin_erase_gesture(&mut self, screen: Point2D, world: Point2D) {
        let doc = self.active_doc_mut();
        doc.history.start_grouping();
        doc.eraser.pressed = true;
        doc.eraser.armed = true;
        doc.eraser.last_screen = Some(screen);
        doc.eraser.last_world = Some(world);
    }

    pub(crate) fn end_erase_gesture(&mut self) {
        let doc = self.active_doc_mut();
        doc.history.end_grouping();
        doc.eraser.pressed = false;
        doc.eraser.armed = false;
        doc.eraser.last_screen = None;
        doc.eraser.last_world = None;
    }

    fn move_selected_node(&mut self, delta: Vector2D, cx: &mut Context<Self>) {
        let doc = self.active_doc();
        if doc.editing_node.is_some() || doc.edge_draft.is_some() || doc.eraser.pressed {
            return;
        }
        let Some(id) = doc.selected_node else {
            return;
        };
        let Some(node) = doc.graph.node(id) else {
            return;
        };
        let from = node.position;
        let to = from.translate(delta);
        let _ = self.active_doc_mut().graph.set_node_position(id, to);
        self.active_doc_mut()
            .history
            .push(GraphChange::MoveNode { id, from, to });
        self.mark_dirty();
        cx.notify();
    }

    pub(crate) fn move_node_up_action(
        &mut self,
        _: &pg_shortcuts::MoveNodeUp,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selected_node(Vector2D::new(0.0, -ARROW_MOVE_STEP), cx);
    }

    pub(crate) fn move_node_down_action(
        &mut self,
        _: &pg_shortcuts::MoveNodeDown,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selected_node(Vector2D::new(0.0, ARROW_MOVE_STEP), cx);
    }

    pub(crate) fn move_node_left_action(
        &mut self,
        _: &pg_shortcuts::MoveNodeLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selected_node(Vector2D::new(-ARROW_MOVE_STEP, 0.0), cx);
    }

    pub(crate) fn move_node_right_action(
        &mut self,
        _: &pg_shortcuts::MoveNodeRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selected_node(Vector2D::new(ARROW_MOVE_STEP, 0.0), cx);
    }

    fn camera_state(&self) -> CameraState {
        CameraState {
            location: self.active_doc().camera.location(),
            scale: self.active_doc().camera.scale(),
        }
    }

    fn save_to_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        match save_project(path, &self.active_doc().graph, self.camera_state()) {
            Ok(()) => {
                self.active_doc_mut().set_title_from_path(path);
                self.active_doc_mut().dirty = false;
                log::info!(target: "pg_app", "project saved; path={}", safe_path(path));
            }
            Err(error) => log::error!(
                target: "pg_app",
                "failed to save project; path={} error={error}",
                safe_path(path)
            ),
        }
        cx.notify();
    }

    fn open_project_at_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        match load_project(path) {
            Ok(project) => {
                let id = self.next_tab_id;
                self.next_tab_id += 1;
                let mut doc =
                    DocumentState::new(id, self.config.language, self.config.history_limit);
                doc.graph = project.graph;
                doc.camera
                    .restore_state(project.camera.location, project.camera.scale);
                doc.set_title_from_path(path);
                doc.dirty = false;
                self.documents.push(doc);
                self.active_tab = self.documents.len() - 1;
                let dock = self.file_dock.clone();
                dock.update(cx, |dock, cx| dock.set_root(path, cx));
                log::info!(target: "pg_app", "project opened; path={}", safe_path(path));
            }
            Err(error) => log::error!(
                target: "pg_app",
                "failed to load project; path={} error={error}",
                safe_path(path)
            ),
        }
        cx.notify();
    }

    pub(crate) fn save_project_action(
        &mut self,
        _: &SaveProject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = self.active_doc().current_path.clone() {
            self.save_to_path(&path, cx);
            return;
        }
        self.save_project_as_action(&SaveProjectAs, window, cx);
    }

    pub(crate) fn save_project_as_action(
        &mut self,
        _: &SaveProjectAs,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let directory = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let receiver = cx.prompt_for_new_path(&directory, Some("untitled.pg.json"));

        cx.spawn(async move |this, cx| match receiver.await {
            Ok(Ok(Some(path))) => {
                if let Some(view) = this.upgrade() {
                    view.update(cx, |state, cx| state.save_to_path(&path, cx));
                }
            }
            Ok(Ok(None)) => {}
            Ok(Err(error)) => eprintln!("save dialog error: {error}"),
            Err(error) => eprintln!("save dialog channel error: {error}"),
        })
        .detach();
    }

    pub(crate) fn open_project_action(
        &mut self,
        _: &OpenProject,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open ProGraph Project".into()),
        });

        cx.spawn(async move |this, cx| match receiver.await {
            Ok(Ok(Some(mut paths))) => {
                if let Some(path) = paths.drain(..).next()
                    && let Some(view) = this.upgrade()
                {
                    view.update(cx, |state, cx| state.open_project_at_path(&path, cx));
                }
            }
            Ok(Ok(None)) => {}
            Ok(Err(error)) => eprintln!("open dialog error: {error}"),
            Err(error) => eprintln!("open dialog channel error: {error}"),
        })
        .detach();
    }

    pub(crate) fn new_tab_action(
        &mut self,
        _: &NewTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_active_edit(window, cx);
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        self.documents.push(DocumentState::new(
            id,
            self.config.language,
            self.config.history_limit,
        ));
        self.active_tab = self.documents.len() - 1;
        cx.notify();
    }

    pub(crate) fn close_tab_action(
        &mut self,
        _: &CloseTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_tab(self.active_tab, window, cx);
    }

    pub(crate) fn next_tab_action(
        &mut self,
        _: &NextTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_active_edit(window, cx);
        self.active_tab = (self.active_tab + 1) % self.documents.len();
        cx.notify();
    }

    pub(crate) fn previous_tab_action(
        &mut self,
        _: &PreviousTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_active_edit(window, cx);
        self.active_tab = self
            .active_tab
            .checked_sub(1)
            .unwrap_or(self.documents.len() - 1);
        cx.notify();
    }

    pub(crate) fn select_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.documents.len() || index == self.active_tab {
            return;
        }
        self.commit_active_edit(window, cx);
        self.active_tab = index;
        cx.notify();
    }

    pub(crate) fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.documents.len() {
            return;
        }

        if index == self.active_tab {
            self.commit_active_edit(window, cx);
        }

        self.documents.remove(index);
        if self.documents.is_empty() {
            let id = self.next_tab_id;
            self.next_tab_id += 1;
            self.documents.push(DocumentState::new(
                id,
                self.config.language,
                self.config.history_limit,
            ));
        }

        self.active_tab = self.active_tab.min(self.documents.len() - 1);
        cx.notify();
    }

    pub(crate) fn reset_camera_action(
        &mut self,
        _: &ResetCamera,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_doc_mut().camera.reset();
        cx.notify();
    }

    pub(crate) fn zoom_to_fit_action(
        &mut self,
        _: &ZoomToFit,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.active_doc().graph.bounding_rect() {
            Some(bounds) => self.active_doc_mut().camera.zoom_to_fit(bounds),
            None => self.active_doc_mut().camera.reset(),
        }
        cx.notify();
    }

    pub(crate) fn undo_action(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_doc().editing_node.is_some() {
            return;
        }
        if let Some(changes) = self.active_doc_mut().history.undo() {
            for change in changes {
                change.revert(&mut self.active_doc_mut().graph);
            }
            self.sanitize_after_history();
            self.mark_dirty();
        }
        cx.notify();
    }

    pub(crate) fn redo_action(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_doc().editing_node.is_some() {
            return;
        }
        if let Some(changes) = self.active_doc_mut().history.redo() {
            for change in changes {
                change.apply(&mut self.active_doc_mut().graph);
            }
            self.sanitize_after_history();
            self.mark_dirty();
        }
        cx.notify();
    }

    fn sanitize_after_history(&mut self) {
        let doc = self.active_doc_mut();
        if doc
            .selected_node
            .is_some_and(|id| doc.graph.node(id).is_none())
        {
            doc.selected_node = None;
        }
        if doc
            .editing_node
            .as_ref()
            .is_some_and(|edit| doc.graph.node(edit.node_id).is_none())
        {
            doc.editing_node = None;
        }
        if doc
            .dragging_node
            .is_some_and(|(id, _)| doc.graph.node(id).is_none())
        {
            doc.dragging_node = None;
        }
        if doc
            .pending_move
            .is_some_and(|(id, _)| doc.graph.node(id).is_none())
        {
            doc.pending_move = None;
        }
        if doc
            .edge_draft
            .as_ref()
            .is_some_and(|draft| doc.graph.node(draft.from).is_none())
        {
            doc.edge_draft = None;
        }
    }

    pub(crate) fn toggle_theme_action(
        &mut self,
        _: &ToggleTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_theme(window, cx);
    }

    fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.config.theme = match self.config.theme {
            Theme::Light => Theme::Dark,
            Theme::Dark => Theme::Light,
        };
        theme::apply(self.config.theme, Some(window), cx);
        let selected = self.config.theme;
        let change = self
            .config_store
            .change(move |config| config.theme = selected);
        self.persist_config(change, cx);
        cx.notify();
    }

    pub(crate) fn toggle_language_action(
        &mut self,
        _: &ToggleLanguage,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_language(cx);
    }

    fn toggle_language(&mut self, cx: &mut Context<Self>) {
        self.config.language = self.config.language.toggle();
        theme::apply_locale(self.config.language);
        self.agent_status = agent_status_text(self.config.language, &self.config.agent_model);
        let untitled: SharedString = text(self.config.language, TextKey::Untitled).into();
        for doc in &mut self.documents {
            if doc.current_path.is_none() {
                doc.title = untitled.clone();
            }
        }
        let language = self.config.language;
        let change = self
            .config_store
            .change(move |config| config.language = language);
        self.persist_config(change, cx);
        cx.notify();
    }

    pub(crate) fn cancel_interaction_action(
        &mut self,
        _: &CancelInteraction,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_open {
            self.settings_open = false;
            cx.notify();
            return;
        }

        let doc = self.active_doc_mut();
        doc.panning = false;
        doc.last_pointer = None;
        doc.dragging_node = None;
        doc.pending_move = None;
        doc.selected_node = None;
        doc.editing_node = None;
        doc.edge_draft = None;
        doc.history.end_grouping();
        doc.eraser = Default::default();
        self.movement_keys.clear();
        cx.notify();
    }

    pub(crate) fn on_key_down(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.active_doc().editing_node.is_some() {
            return;
        }
        let Some(key) = crate::input::movement_key(key) else {
            return;
        };
        self.movement_keys.press(key);
        cx.notify();
    }

    pub(crate) fn on_key_up(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.active_doc().editing_node.is_some() {
            return;
        }
        if let Some(key) = crate::input::movement_key(key) {
            self.movement_keys.release(key);
            cx.notify();
        }
    }

    pub(crate) fn on_scroll(
        &mut self,
        screen: Point<Pixels>,
        scroll_y: f32,
        cx: &mut Context<Self>,
    ) {
        if self.active_doc().editing_node.is_some() || scroll_y == 0.0 {
            return;
        }
        let factor = if scroll_y > 0.0 { 0.9 } else { 1.1 };
        self.active_doc_mut()
            .camera
            .zoom_at_screen(pointer_position(screen), factor);
        cx.notify();
    }

    pub(crate) fn on_left_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_doc().editing_node.is_some() {
            return;
        }

        let world_position = self.world_position(event.position);
        if let Some(id) = self.active_doc().graph.node_at(world_position) {
            if event.modifiers.shift {
                self.start_edge_draft(id, world_position);
                cx.notify();
                return;
            }

            self.active_doc_mut().selected_node = Some(id);
            if event.click_count >= 2 {
                self.active_doc_mut().dragging_node = None;
                self.begin_text_edit(id, window, cx);
                return;
            }
            self.begin_node_drag(id, world_position);
        } else {
            self.active_doc_mut().selected_node = None;
            self.active_doc_mut().dragging_node = None;
            if event.click_count >= 2 {
                self.add_node_at(world_position);
            }
        }
        cx.notify();
    }

    pub(crate) fn on_middle_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let doc = self.active_doc_mut();
        doc.panning = true;
        doc.last_pointer = Some(pointer_position(event.position));
        cx.notify();
    }

    pub(crate) fn on_right_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_doc().editing_node.is_some() {
            return;
        }
        window.prevent_default();
        cx.stop_propagation();

        let screen_position = pointer_position(event.position);
        let world_position = self.world_position(event.position);
        self.begin_erase_gesture(screen_position, world_position);
        self.delete_node_at(world_position);
        cx.notify();
    }

    pub(crate) fn on_mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.active_doc().editing_node.is_some() {
            return;
        }

        if self.active_doc().edge_draft.is_some() {
            let world = self.world_position(event.position);
            self.update_edge_draft(world);
            cx.notify();
            return;
        }

        if self.active_doc().eraser.pressed {
            let screen_position = pointer_position(event.position);
            let world_position = self.active_doc().camera.view_to_world(screen_position);
            let armed = self.active_doc().eraser.armed;
            self.active_doc_mut().eraser.last_screen = Some(screen_position);
            self.active_doc_mut().eraser.last_world = Some(world_position);
            if armed {
                self.delete_node_at(world_position);
            }
            cx.notify();
            return;
        }

        if self.active_doc().dragging_node.is_some() {
            let world_position = self.world_position(event.position);
            let Some((id, offset)) = self.active_doc().dragging_node else {
                return;
            };
            let _ = self
                .active_doc_mut()
                .graph
                .set_node_position(id, world_position + offset);
            cx.notify();
            return;
        }

        if !self.active_doc().panning {
            return;
        }

        let current = pointer_position(event.position);
        if let Some(last) = self.active_doc().last_pointer {
            self.active_doc_mut()
                .camera
                .pan_by_screen_delta(Vector2D::new(current.x - last.x, current.y - last.y));
        }
        self.active_doc_mut().last_pointer = Some(current);
        cx.notify();
    }

    pub(crate) fn on_left_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        if self.active_doc().edge_draft.is_some() {
            let world = self.world_position(event.position);
            self.finish_edge_draft(world);
            cx.notify();
            return;
        }
        self.finish_node_drag();
        cx.notify();
    }

    pub(crate) fn on_left_up_out(&mut self, cx: &mut Context<Self>) {
        self.finish_node_drag();
        self.active_doc_mut().edge_draft = None;
        cx.notify();
    }

    pub(crate) fn on_right_up(&mut self, cx: &mut Context<Self>) {
        self.end_erase_gesture();
        cx.notify();
    }

    pub(crate) fn on_middle_up(&mut self, cx: &mut Context<Self>) {
        let doc = self.active_doc_mut();
        doc.panning = false;
        doc.last_pointer = None;
        cx.notify();
    }
}

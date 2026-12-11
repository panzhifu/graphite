use gpui_kit::*;
use pg_config::Theme;
use pg_geometry::Vector2D;
use pg_i18n::{TextKey, text};
use pg_runtime::CanvasCommand;
use pg_shortcuts::{CancelInteraction, ToggleLanguage, ToggleTheme};

use crate::app_state::{AppState, agent_status_text};
use crate::theme;

impl AppState {
    pub(crate) fn sanitize_after_history(&mut self) {
        let selected_exists = self
            .active_doc()
            .selected_node
            .is_some_and(|id| self.runtime.node(id).is_some());
        let editing_exists = self
            .active_doc()
            .editing_node
            .as_ref()
            .is_some_and(|edit| self.runtime.node(edit.node_id).is_some());
        let dragging_exists = self
            .active_doc()
            .dragging_node
            .is_some_and(|(id, _)| self.runtime.node(id).is_some());
        let pending_exists = self
            .active_doc()
            .pending_move
            .is_some_and(|(id, _)| self.runtime.node(id).is_some());
        let draft_exists = self
            .active_doc()
            .edge_draft
            .as_ref()
            .is_some_and(|draft| self.runtime.node(draft.from).is_some());

        let doc = self.active_doc_mut();
        if !selected_exists {
            doc.selected_node = None;
        }
        if !editing_exists {
            doc.editing_node = None;
        }
        if !dragging_exists {
            doc.dragging_node = None;
        }
        if !pending_exists {
            doc.pending_move = None;
        }
        if !draft_exists {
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

    pub(crate) fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(crate) fn toggle_language(&mut self, cx: &mut Context<Self>) {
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
        doc.eraser = Default::default();
        self.runtime.end_history_group();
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
        self.sync_canvas_viewport();
        let factor = if scroll_y > 0.0 { 0.9 } else { 1.1 };
        self.runtime.zoom_at(self.pointer_position(screen), factor);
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

        self.sync_canvas_viewport();
        let world_position = self.world_position(event.position);
        if let Some(id) = self.runtime.node_at(world_position) {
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
                let _ = self.add_node_at(world_position);
            }
        }
        cx.notify();
    }

    pub(crate) fn on_middle_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        self.sync_canvas_viewport();
        let position = self.pointer_position(event.position);
        let doc = self.active_doc_mut();
        doc.panning = true;
        doc.last_pointer = Some(position);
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

        self.sync_canvas_viewport();
        let screen_position = self.pointer_position(event.position);
        let world_position = self.world_position(event.position);
        self.begin_erase_gesture(screen_position, world_position);
        self.delete_node_at(world_position);
        cx.notify();
    }

    pub(crate) fn on_mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.active_doc().editing_node.is_some() {
            return;
        }

        self.sync_canvas_viewport();
        if self.active_doc().edge_draft.is_some() {
            let world = self.world_position(event.position);
            self.update_edge_draft(world);
            cx.notify();
            return;
        }

        if self.active_doc().eraser.pressed {
            let screen_position = self.pointer_position(event.position);
            let world_position = self.runtime.screen_to_world(screen_position);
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
            let _ = self.execute_for_active(CanvasCommand::MoveNode {
                id,
                to: world_position + offset,
            });
            cx.notify();
            return;
        }

        if !self.active_doc().panning {
            return;
        }

        let current = self.pointer_position(event.position);
        if let Some(last) = self.active_doc().last_pointer {
            self.runtime
                .pan_by_screen_delta(Vector2D::new(current.x - last.x, current.y - last.y));
        }
        self.active_doc_mut().last_pointer = Some(current);
        cx.notify();
    }

    pub(crate) fn on_left_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        self.sync_canvas_viewport();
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

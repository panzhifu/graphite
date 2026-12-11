use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::*;
use pg_geometry::Point2D;
use pg_model::{DEFAULT_NODE_SIZE, EdgeKind, NodeId, NodeTypeId, TextPayload};
use pg_runtime::{CanvasCommand, CanvasEvent};
use pg_shortcuts::{AddNode, CreateChildNode, CreateSiblingNode, DeleteSelection, EditNode};

use crate::app_state::{AGENT_OUTPUT_LIMIT, AppState, child_node_position, text_node_size};
use crate::input::canvas_position;
use crate::workspace::{EdgeDraft, TextEdit};

impl AppState {
    pub(crate) fn trim_agent_output(&mut self) {
        if self.agent_output.len() <= AGENT_OUTPUT_LIMIT {
            return;
        }

        let mut start = self.agent_output.len() - AGENT_OUTPUT_LIMIT;
        while start < self.agent_output.len() && !self.agent_output.is_char_boundary(start) {
            start += 1;
        }
        self.agent_output = self.agent_output[start..].to_string();
    }

    pub(crate) fn sync_canvas_viewport(&mut self) {
        if let Some(bounds) = self.canvas_bounds.get()
            && !bounds.size.is_empty()
        {
            self.runtime.set_viewport(bounds.size);
        }
    }

    pub(crate) fn pointer_position(&self, screen: Point<Pixels>) -> Point2D {
        let origin = self
            .canvas_bounds
            .get()
            .map(|bounds| bounds.origin)
            .unwrap_or(Point2D::ORIGIN);
        canvas_position(screen, origin)
    }

    pub(crate) fn world_position(&self, screen: Point<Pixels>) -> Point2D {
        self.runtime.screen_to_world(self.pointer_position(screen))
    }

    pub(crate) fn add_node_via_runtime(&mut self, command: CanvasCommand) -> Option<NodeId> {
        match self.runtime.execute(command) {
            Ok(events) => events.iter().find_map(|event| match event {
                CanvasEvent::NodeAdded { id, .. } => Some(*id),
                _ => None,
            }),
            Err(error) => {
                log::error!(target: "pg_app", "failed to add node: {error}");
                None
            }
        }
    }

    pub(crate) fn execute_for_active(
        &mut self,
        command: CanvasCommand,
    ) -> pg_runtime::CommandResult<()> {
        self.runtime.execute(command).map(|_| ())
    }

    pub(crate) fn add_node_at(&mut self, world_position: Point2D) -> Option<NodeId> {
        let label = format!("新想法 {}", self.runtime.node_count() + 1);
        let id = self.add_node_via_runtime(CanvasCommand::AddNode {
            kind: NodeTypeId::text(),
            position: world_position,
            size: DEFAULT_NODE_SIZE,
            payload: TextPayload::new(label).to_value(),
        })?;
        self.active_doc_mut().selected_node = Some(id);
        Some(id)
    }

    pub(crate) fn add_node_action(&mut self, _: &AddNode, _: &mut Window, cx: &mut Context<Self>) {
        let viewport = self.runtime.camera().viewport_size();
        let center = self
            .runtime
            .screen_to_world(Point2D::new(viewport.width * 0.5, viewport.height * 0.5));
        let _ = self.add_node_at(center);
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
            && let Some(parent) = self.runtime.node(parent_id).cloned()
        {
            let child_index = self
                .runtime
                .graph()
                .edges()
                .filter(|edge| edge.from == parent_id)
                .count();
            let position = child_node_position(&parent, child_index);
            let Some(child_id) = self.add_node_at(position) else {
                return;
            };

            let _ = self.execute_for_active(CanvasCommand::AddEdge {
                from: parent_id,
                to: child_id,
                kind: EdgeKind::Line,
            });

            child_id
        } else {
            let viewport = self.runtime.camera().viewport_size();
            let center = self
                .runtime
                .screen_to_world(Point2D::new(viewport.width * 0.5, viewport.height * 0.5));
            let Some(child_id) = self.add_node_at(center) else {
                return;
            };
            child_id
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
            && let Some(selected_node) = self.runtime.node(selected_id).cloned()
        {
            let parent_id = self
                .runtime
                .graph()
                .edges()
                .filter(|edge| edge.to == selected_id)
                .min_by_key(|edge| edge.id)
                .map(|edge| edge.from);

            if let Some(parent_id) = parent_id
                && let Some(parent) = self.runtime.node(parent_id).cloned()
            {
                let child_index = self
                    .runtime
                    .graph()
                    .edges()
                    .filter(|edge| edge.from == parent_id)
                    .count();
                let position = child_node_position(&parent, child_index);
                let Some(sibling_id) = self.add_node_at(position) else {
                    return;
                };

                let _ = self.execute_for_active(CanvasCommand::AddEdge {
                    from: parent_id,
                    to: sibling_id,
                    kind: EdgeKind::Line,
                });

                sibling_id
            } else {
                let position = Point2D::new(
                    selected_node.position.x,
                    selected_node.position.y + selected_node.size.height + 24.0,
                );
                let Some(sibling_id) = self.add_node_at(position) else {
                    return;
                };
                sibling_id
            }
        } else {
            let viewport = self.runtime.camera().viewport_size();
            let center = self
                .runtime
                .screen_to_world(Point2D::new(viewport.width * 0.5, viewport.height * 0.5));
            let Some(sibling_id) = self.add_node_at(center) else {
                return;
            };
            sibling_id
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

        let Some(node) = self.runtime.node(id) else {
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
                        let _ = this.execute_for_active(CanvasCommand::ResizeNode {
                            id,
                            to: text_node_size(&value),
                        });
                        cx.notify();
                    }
                    InputEvent::Focus => {}
                },
            );

        let focus_handle = input.read(cx).focus_handle(cx);
        window.focus(&focus_handle, cx);
        input.update(cx, |state, state_cx| state.select_all(window, state_cx));

        self.runtime.start_history_group();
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
            .runtime
            .node(id)
            .and_then(TextPayload::from_node)
            .map(TextPayload::to_value);
        let to_payload = TextPayload::new(text.clone()).to_value();
        let to_size = self
            .runtime
            .node(id)
            .map(|node| node.size)
            .unwrap_or(original_size);

        if let Some(from_payload) = from_payload
            && (from_payload != to_payload || original_size != to_size)
        {
            let _ = self.execute_for_active(CanvasCommand::SetPayload {
                id,
                payload: to_payload,
            });
        }

        self.runtime.end_history_group();
        self.active_doc_mut().editing_node = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(crate) fn commit_active_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        let Some(id) = self.runtime.node_at(world_position) else {
            return false;
        };

        let _ = self.execute_for_active(CanvasCommand::RemoveNode { id });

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

        let pos = self.runtime.node(id).map(|node| node.position);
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

        let Some(target) = self.runtime.node_at(end) else {
            return false;
        };
        if target == draft.from {
            return false;
        }

        let _ = self.execute_for_active(CanvasCommand::AddEdge {
            from: draft.from,
            to: target,
            kind: EdgeKind::Line,
        });
        self.active_doc_mut().selected_node = Some(target);
        true
    }

    pub(crate) fn begin_node_drag(&mut self, id: NodeId, world_position: Point2D) {
        let node_position = self.runtime.node(id).unwrap().position;
        self.runtime.start_history_group();
        let doc = self.active_doc_mut();
        doc.selected_node = Some(id);
        doc.pending_move = Some((id, node_position));
        doc.dragging_node = Some((id, node_position - world_position));
    }

    pub(crate) fn finish_node_drag(&mut self) {
        let doc = self.active_doc_mut();
        let dragged = doc.dragging_node.take().is_some();
        doc.pending_move = None;
        if dragged {
            self.runtime.end_history_group();
        }
    }

    pub(crate) fn begin_erase_gesture(&mut self, screen: Point2D, world: Point2D) {
        self.runtime.start_history_group();
        let doc = self.active_doc_mut();
        doc.eraser.pressed = true;
        doc.eraser.armed = true;
        doc.eraser.last_screen = Some(screen);
        doc.eraser.last_world = Some(world);
    }

    pub(crate) fn end_erase_gesture(&mut self) {
        self.runtime.end_history_group();
        let doc = self.active_doc_mut();
        doc.eraser.pressed = false;
        doc.eraser.armed = false;
        doc.eraser.last_screen = None;
        doc.eraser.last_world = None;
    }
}

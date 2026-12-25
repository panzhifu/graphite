//! Canvas tab management via gpui-kit's native dock.
//!
//! Each open canvas owns an `AppState` and a `CanvasPanel`, installed as a
//! native panel in the dock center. gpui-kit owns tab order, activation,
//! drag-to-split and resizable dividers. The workspace caches the focused
//! pane's entities so the rest of the app keeps operating on that canvas.

use super::*;

impl Workspace {
    /// Reconcile the pane registry with the dock after a native tab close/drag.
    pub(crate) fn reconcile_panes(&mut self, cx: &mut Context<Self>) {
        let open = self.area.read(cx).layout(DockPlacement::Center);
        if let Some(tree) = open {
            let ids: Vec<_> = tree.panels().collect();
            self.panes.retain(|pane| {
                let pid = gpui_kit::component::dock::PanelId::from(pane.canvas.entity_id());
                ids.contains(&pid)
            });
        }
        if self.focused_pane >= self.panes.len() {
            self.focused_pane = self.panes.len().saturating_sub(1);
        }
        if let Some(pane) = self.panes.get(self.focused_pane) {
            let focused = pane.state.clone();
            self.state = focused.clone();
            self.canvas = pane.canvas.clone();
            self.outline
                .update(cx, |p, cx| p.set_state(focused.clone(), cx));
            self.resources
                .update(cx, |p, cx| p.set_state(focused.clone(), cx));
            self.inspector.update(cx, |p, cx| p.set_state(focused, cx));
        }
        cx.notify();
    }

    /// Mirror every pane's live document into its tab snapshot before a save
    /// or workspace persist, so snapshot readers see the latest edits.
    pub(crate) fn sync_all_panes(&self, cx: &mut gpui_kit::App) {
        for pane in &self.panes {
            pane.state.update(cx, |s, _| {
                if !s.show_welcome {
                    s.sync_active();
                }
            });
        }
    }

    /// Add a new canvas document as a native dock panel.
    pub(crate) fn add_document_panel(
        &mut self,
        document: pg_model::Document,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let actor = pg_model::ActorId::from_u128(self.panes.len() as u128 + 1);
        let mut state = self.panes[self.focused_pane]
            .state
            .read(cx)
            .fork_for_pane(actor);
        state.engine.replace_document(document);
        state.engine.set_local_actor(actor);
        state.document_title = title;
        state.selection = pg_interaction::Selection::new();
        state.history = pg_history::DocumentHistory::new();
        state.event_cursor = None;
        state.event_feed.clear();
        state.last_event_change_count = 0;
        state.dirty = false;
        let state = cx.new(|_| state);
        let canvas = cx.new(|cx| CanvasPanel::new(state.clone(), window, cx));
        let handle = gpui_kit::component::dock::panel_handle(canvas.clone());
        self.area.update(cx, |area, cx| {
            area.add_panel_view(handle, DockPlacement::Center, None, window, cx)
        });
        self.panes.push(CanvasPane { state, canvas });
        self.focus_pane(self.panes.len() - 1, cx);
    }

    /// Make `index` the focused pane: mirror its entities into the cached
    /// `state`/`canvas` fields that the rest of the workspace reads.
    pub(crate) fn focus_pane(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.panes.len() {
            return;
        }
        self.focused_pane = index;
        self.state = self.panes[index].state.clone();
        self.canvas = self.panes[index].canvas.clone();
        let focused = self.state.clone();
        self.outline
            .update(cx, |p, cx| p.set_state(focused.clone(), cx));
        self.resources
            .update(cx, |p, cx| p.set_state(focused.clone(), cx));
        self.inspector.update(cx, |p, cx| p.set_state(focused, cx));
        cx.notify();
    }
}

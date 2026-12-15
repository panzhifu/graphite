//! Split-pane management for the workspace.
//!
//! Each pane owns an `AppState` and `CanvasPanel`; the workspace caches the
//! focused pane's entities so the rest of the app keeps reading `self.state`.

use super::*;

impl Workspace {
    /// Number of open split panes.
    pub(crate) fn pane_count(&self) -> usize {
        self.panes.len()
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

    /// Document ids currently live in any pane. Used to avoid two panes
    /// editing the same cloned document concurrently.
    pub(crate) fn active_document_ids(&self, cx: &gpui_kit::App) -> Vec<pg_model::DocumentId> {
        self.panes
            .iter()
            .map(|pane| pane.state.read(cx).document.id)
            .collect()
    }

    /// Apply the center dock layout for the current set of panes.
    pub(crate) fn apply_pane_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut layout = DockLayout::h_split();
        for (i, pane) in self.panes.iter().enumerate() {
            let child = DockLayout::tabs()
                .panel(pane.canvas.clone())
                .active_index(0);
            let size = if i + 1 < self.panes.len() {
                Some(px(400.))
            } else {
                None
            };
            layout = layout.child(child, size);
        }
        if self.panes.len() == 1 {
            self.area.update(cx, |area, cx| {
                area.set_center(
                    DockLayout::tabs().panel(self.panes[0].canvas.clone()),
                    window,
                    cx,
                );
            });
        } else {
            self.area
                .update(cx, |area, cx| area.set_center(layout, window, cx));
        }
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

    /// Split the focused pane, opening a different tab in the new pane when
    /// available so the two panes never edit the same live document.
    pub(crate) fn split_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panes.len() >= 2 {
            return;
        }
        let source = self.panes[self.focused_pane].state.clone();
        source.update(cx, |s, _| s.sync_active());
        let active_ids = self.active_document_ids(cx);
        let actor = pg_model::ActorId::from_u128(2);
        let fork = source.read(cx).fork_for_pane(actor);
        let forked = cx.new(|_| fork);
        // Prefer another open tab so the two panes show different canvases.
        // If every tab is already open in the other pane, add a fresh scratch
        // canvas rather than editing a cloned document twice.
        let other_index = {
            let s = forked.read(cx);
            (0..s.tab_count())
                .find(|&i| i != s.active_tab && !active_ids.contains(&s.tabs[i].document.id))
        };
        if let Some(index) = other_index {
            forked.update(cx, |s, _| s.switch_tab(index));
        } else {
            forked.update(cx, |s, _| s.open_scratch_canvas());
        }
        let canvas = cx.new(|cx| CanvasPanel::new(forked.clone(), window, cx));
        self.panes.push(CanvasPane {
            state: forked,
            canvas,
        });
        let index = self.panes.len() - 1;
        self.focus_pane(index, cx);
        self.apply_pane_layout(window, cx);
    }

    pub(crate) fn close_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panes.len() <= 1 {
            return;
        }
        // Mirror the closing pane's live edits back into its tab snapshot.
        self.panes[self.focused_pane]
            .state
            .update(cx, |s, _| s.sync_active());
        let closing = self.focused_pane;
        self.panes.remove(closing);
        let next = closing.min(self.panes.len() - 1);
        self.focus_pane(next, cx);
        self.apply_pane_layout(window, cx);
    }

    pub(crate) fn focus_next_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panes.len() <= 1 {
            return;
        }
        let next = (self.focused_pane + 1) % self.panes.len();
        self.focus_pane(next, cx);
        let handle = self.canvas_focus_handle(cx);
        handle.focus(window, cx);
    }
}

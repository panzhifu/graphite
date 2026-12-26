use super::*;
use crate::canvas_tab::CanvasTabSnapshot;
use gpui_kit::component::dock::{PanelId, panel_handle};

impl AppState {
    fn take_workspace(&mut self, previous: &mut AppState) -> bool {
        let Some(index) = previous.tab_for(self.engine.document().id) else {
            return false;
        };
        let old = CanvasTabSnapshot::from_state(previous);
        self.tabs = std::mem::replace(&mut previous.tabs, vec![old]);
        self.active_tab = index;
        previous.active_tab = 0;
        self.catalog = std::mem::take(&mut previous.catalog);
        self.project_store = previous.project_store.take();
        self.project_id = previous.project_id.take();
        self.project = previous.project.take();
        self.preferences.clone_from(&previous.preferences);
        self.autosave_seconds = previous.autosave_seconds;
        self.catalog.reveal(self.engine.document().id);
        true
    }
}

impl Workspace {
    pub(crate) fn sync_all_panes(&self, cx: &mut gpui_kit::App) {
        self.state.update(cx, |s, cx| {
            if s.show_welcome {
                return;
            }
            s.sync_active();
            for pane in &self.panes {
                if pane.state == self.state {
                    continue;
                }
                let other = pane.state.read(cx);
                if let Some(i) = s.tab_for(other.engine.document().id)
                    && i != s.active_tab
                {
                    let current = &s.tabs[i];
                    if current.document.state_version() == other.engine.document().state_version()
                        && current.title == other.document_title
                        && current.dirty == other.dirty
                    {
                        continue;
                    }
                    let title = current.title.clone();
                    s.tabs[i] = CanvasTabSnapshot::from_state(other);
                    s.tabs[i].title = title;
                }
            }
        });
    }

    pub(super) fn apply_saved_flags(&self, cx: &mut Context<Self>) {
        for pane in &self.panes {
            if pane.state == self.state {
                continue;
            }
            pane.state.update(cx, |other, cx| {
                let s = self.state.read(cx);
                if let Some(i) = s.tab_for(other.engine.document().id) {
                    let dirty = s.tab_dirty(i);
                    let title = &s.tabs[i].title;
                    if other.dirty == dirty && other.document_title == *title {
                        return;
                    }
                    other.dirty = dirty;
                    other.document_title.clone_from(title);
                    cx.notify();
                }
            });
        }
    }

    pub(super) fn present_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (active, tabs) = {
            let state = self.state.read(cx);
            (state.active_tab, state.tabs.clone())
        };

        let mut keep = Vec::with_capacity(tabs.len().max(1));
        keep.push(CanvasPane {
            state: self.state.clone(),
            canvas: self.canvas.clone(),
        });
        let mut structure_changed = false;
        let mut visual_changed = false;
        for (i, tab) in tabs.into_iter().enumerate() {
            if i == active {
                continue;
            }
            if let Some(pane) = self.panes.iter().find(|p| {
                p.state != self.state && p.state.read(cx).engine.document().id == tab.document.id
            }) {
                let current = pane.state.read(cx);
                let same_document =
                    current.engine.document().state_version() == tab.document.state_version();
                let same_header = current.document_title == tab.title && current.dirty == tab.dirty;
                if !same_document || !same_header {
                    if same_document {
                        let title = tab.title.clone();
                        let dirty = tab.dirty;
                        pane.state.update(cx, |other, cx| {
                            other.document_title = title;
                            other.dirty = dirty;
                            cx.notify();
                        });
                    } else {
                        pane.state.update(cx, |other, cx| {
                            tab.restore_into(other);
                            other.sync_active();
                            cx.notify();
                        });
                    }
                    visual_changed = true;
                }
                keep.push(CanvasPane {
                    state: pane.state.clone(),
                    canvas: pane.canvas.clone(),
                });
                continue;
            }
            structure_changed = true;
            let source = self.state.read(cx);
            let mut other = source.fork_for_pane(source.actor);
            other.tabs = vec![tab.clone()];
            other.active_tab = 0;
            tab.restore_into(&mut other);
            let state = cx.new(|_| other);
            cx.observe(&state, |_, _, cx| cx.notify()).detach();
            let canvas = cx.new(|cx| CanvasPanel::new(state.clone(), window, cx));
            self.area.update(cx, |a, cx| {
                a.add_panel_view(
                    panel_handle(canvas.clone()),
                    DockPlacement::Center,
                    None,
                    window,
                    cx,
                )
            });
            keep.push(CanvasPane { state, canvas });
        }
        let old = std::mem::replace(&mut self.panes, keep);
        self.focused_pane = 0;
        let mut removed = false;
        for pane in old {
            if !self.panes.iter().any(|p| p.state == pane.state) {
                self.area
                    .update(cx, |area, cx| area.remove_panel(pane.canvas, window, cx));
                removed = true;
            }
        }
        if structure_changed {
            self.area.update(cx, |area, cx| {
                area.select_panel(PanelId::from(self.canvas.entity_id()), window, cx);
            });
            self.focus_body(window, cx);
        }
        if structure_changed || removed || visual_changed {
            cx.notify();
        }
    }

    pub(super) fn focus_pane(&mut self, index: usize, cx: &mut Context<Self>) {
        let target = self.panes[index].state.clone();
        if target == self.state {
            return;
        }
        self.sync_all_panes(cx);
        let transferred = self.state.update(cx, |previous, cx| {
            target.update(cx, |next, cx| {
                cx.notify();
                next.take_workspace(previous)
            })
        });
        if !transferred {
            return;
        }
        self.file_request += 1;
        self.focused_pane = index;
        self.state = target.clone();
        self.canvas = self.panes[index].canvas.clone();
        self.outline
            .update(cx, |p, cx| p.set_state(target.clone(), cx));
        self.resources
            .update(cx, |p, cx| p.set_state(target.clone(), cx));
        self.inspector.update(cx, |p, cx| p.set_state(target, cx));
        cx.notify();
    }
}

#[test]
fn switching_focus_transfers_the_only_writable_file_binding() {
    let mut source = crate::app_state::tests::test_state();
    let doc = crate::seed::seed_document().0;
    let path = std::env::temp_dir().join(format!("{}.graphite", doc.id));
    let file = pg_storage::CanvasFile::save_as(&path, &doc).unwrap();
    source.open_file((doc, file)).unwrap();
    source.create_default_shape_at(pg_model::Point2D::ORIGIN);
    source.open_scratch_canvas();
    let mut other = source.fork_for_pane(source.actor);
    source.tabs[0].clone().restore_into(&mut other);
    assert!(other.try_save_tab(0).is_err());
    assert!(other.take_workspace(&mut source));
    assert!(source.catalog.standalone.is_empty());
    assert_eq!(other.dirty_tabs(), [0]);
    other.try_save_tab(0).unwrap();
    assert_eq!(
        pg_storage::CanvasFile::open(&path).unwrap().0.nodes().len(),
        1
    );
}

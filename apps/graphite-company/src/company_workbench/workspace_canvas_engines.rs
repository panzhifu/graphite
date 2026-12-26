//! Adapter that lends the app's currently open canvas engines to the workbench.
//!
//! `AppState` owns one active `CommandEngine` plus snapshots of inactive tabs
//! in `tabs: Vec<CanvasTabSnapshot>`. Rather than duplicating that state (the
//! workbench host explicitly avoids a second canvas index), this adapter
//! snapshots the open engines into a short-lived owned registry that
//! implements [`CanvasEngines`] and can be passed straight to
//! [`crate::company_workbench::host::CompanyWorkbenchHost::new`].
//!
//! For the active tab, the snapshot clones `AppState::engine` (preserving its
//! plugin registry); for inactive tabs, `CanvasTabSnapshot::document` is
//! wrapped in a fresh `CommandEngine` with the state's local actor applied.
//! Edits performed through the workbench go through `CommandEngine::submit`
//! and must be synchronized back into `AppState` by the host (e.g. via
//! `CanvasTabSnapshot::from_state` / `restore_into`) when the tab is switched
//! or saved. No GPUI widgets are touched here.

use std::collections::BTreeMap;

use pg_error::AppResult;
use pg_model::{CommandEngine, Document, DocumentId};

use super::host::{CanvasEngines, EngineMap};

/// Owned registry of the app's open canvas engines, refreshed from the host.
#[derive(Default)]
pub struct CachedWorkspaceCanvasEngines {
    engines: EngineMap,
}

impl CachedWorkspaceCanvasEngines {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn engines(&self) -> &EngineMap {
        &self.engines
    }

    pub fn engines_mut(&mut self) -> &mut EngineMap {
        &mut self.engines
    }

    /// Refresh the registry from the host's currently open canvases.
    pub fn refresh<F: Fn() -> Vec<CommandEngine>>(&mut self, collect: F) {
        let mut next = EngineMap::new();
        for engine in collect() {
            next.insert(engine);
        }
        self.engines = next;
    }

    /// Register a single engine directly (e.g. for tests or one-canvas hosts).
    pub fn insert(&mut self, engine: CommandEngine) -> Option<CommandEngine> {
        self.engines.insert(engine)
    }

    /// Number of distinct open canvases registered.
    pub fn open_canvas_count(&self) -> usize {
        self.engines.len()
    }

    /// Look up a registered canvas by its document id.
    pub fn find_open_canvas(&self, canvas_id: DocumentId) -> Option<DocumentId> {
        self.engines
            .get(canvas_id)
            .map(|engine| engine.document().id)
    }
}

impl CanvasEngines for CachedWorkspaceCanvasEngines {
    fn resolve(&self, canvas_id: DocumentId) -> AppResult<Document> {
        self.engines.resolve(canvas_id)
    }

    fn engine(&self, canvas_id: DocumentId) -> AppResult<&CommandEngine> {
        self.engines.engine(canvas_id)
    }

    fn engine_mut(&mut self, canvas_id: DocumentId) -> AppResult<&mut CommandEngine> {
        self.engines.engine_mut(canvas_id)
    }
}

/// Build a snapshot of the engines currently open in `AppState`.
///
/// Call this with `&state` whenever the host refreshes the workbench. The
/// returned engines are clones of the open documents; they are not a second
/// authoritative canvas index.
pub fn collect_app_state_engines(state: &crate::app_state::AppState) -> Vec<CommandEngine> {
    let active_id = state.engine.document().id;
    let mut engines = Vec::with_capacity(state.tab_count());
    engines.push(CommandEngine::with_plugins(
        state.engine.document().clone(),
        state.engine.plugins_arc().clone(),
    ));
    for tab in &state.tabs {
        if tab.document.id == active_id {
            continue;
        }
        let mut document = tab.document.clone();
        document.set_local_actor(state.actor);
        engines.push(CommandEngine::with_plugins(
            document,
            state.engine.plugins_arc().clone(),
        ));
    }
    engines
}

/// Create a refreshed [`CachedWorkspaceCanvasEngines`] bound to `AppState`.
pub fn from_app_state(state: &crate::app_state::AppState) -> CachedWorkspaceCanvasEngines {
    let mut engines = CachedWorkspaceCanvasEngines::new();
    engines.refresh(|| collect_app_state_engines(state));
    engines
}

/// Helper to register a closure-sourced engine set into the cache.
pub fn register_open_canvases<F: Fn() -> Vec<CommandEngine>>(
    engines: &mut CachedWorkspaceCanvasEngines,
    collect: F,
) {
    engines.refresh(collect);
}

/// Iterate the document ids currently registered in the cache.
pub fn open_canvas_ids(engines: &CachedWorkspaceCanvasEngines) -> BTreeMap<DocumentId, DocumentId> {
    let mut ids = BTreeMap::new();
    for (id, engine) in engines.engines().iter() {
        ids.insert(*id, engine.document().id);
    }
    ids
}

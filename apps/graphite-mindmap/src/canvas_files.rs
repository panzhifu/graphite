use crate::{
    app_state::AppState,
    project_tabs::{make_tab, title},
};
use pg_error::{AppError, AppResult, ErrorCode};
use pg_model::{Document, DocumentId};
use pg_storage::CanvasFile;
use std::path::Path;

fn stale() -> AppError {
    AppError::new(
        ErrorCode::StaleData,
        "Canvas identity or destination changed",
    )
}

impl AppState {
    pub(crate) fn append_document(&mut self, mut doc: Document, name: String) {
        if self.show_welcome
            && self.tabs.len() == 1
            && !self.dirty
            && self.project_id.is_none()
            && self.catalog.standalone.is_empty()
        {
            self.tabs.clear();
        } else {
            self.sync_active();
        }
        doc.set_local_actor(self.actor);
        let tab = make_tab(doc, name, Default::default());
        self.active_tab = self.tabs.len();
        self.tabs.push(tab.clone());
        tab.restore_into(self);
        self.show_welcome = false;
    }

    pub(crate) fn open_file(&mut self, (doc, file): (Document, CanvasFile)) -> AppResult<()> {
        let id = doc.id;
        if self.tab_for(id).is_some()
            || self.catalog.files.contains_key(&id)
            || self
                .catalog
                .standalone
                .values()
                .any(|f| f.path() == file.path())
        {
            return Err(stale());
        }
        self.append_document(doc, title(file.path()));
        self.catalog.standalone.insert(id, file);
        Ok(())
    }

    pub(crate) fn needs_path(&self, i: usize) -> bool {
        self.tabs.get(i).is_some_and(|t| {
            self.project_id.is_none() && !self.catalog.standalone.contains_key(&t.document.id)
        })
    }

    pub(crate) fn save_file_as(&mut self, id: DocumentId, path: &Path) -> AppResult<()> {
        if self.show_welcome
            || self.engine.document().id != id
            || self.tab_for(id) != Some(self.active_tab)
        {
            return Err(stale());
        }
        if let Some(root) = self
            .project_store
            .as_ref()
            .and_then(|store| store.folder_root())
        {
            let managed = root.join(pg_storage::CANVAS_DIR);
            if path.starts_with(&managed)
                || path
                    .parent()
                    .and_then(|p| p.canonicalize().ok())
                    .is_some_and(|parent| {
                        managed
                            .canonicalize()
                            .is_ok_and(|root| parent.starts_with(root))
                    })
            {
                return Err(stale());
            }
        }
        if self
            .catalog
            .standalone
            .values()
            .any(|file| file.path() == path)
        {
            return Err(stale());
        }
        if self.catalog.files.contains_key(&id) {
            let mut copy = self.engine.document().clone();
            copy.id = DocumentId::new();
            let file = CanvasFile::save_as(path, &copy)?;
            self.open_file((copy, file))?;
        } else {
            let file = CanvasFile::save_as(path, &self.engine)?;
            self.catalog.standalone.insert(id, file);
            self.document_title = title(path);
            self.dirty = false;
            self.sync_active();
        }
        Ok(())
    }

    pub fn try_save_tab(&mut self, index: usize) -> AppResult<()> {
        let tab = self.tabs.get(index).ok_or_else(stale)?;
        let doc = if self.active_tab == index {
            self.engine.document()
        } else {
            &tab.document
        };
        let id = doc.id;
        if id != tab.document.id
            || self.catalog.repairs.contains_key(&id)
            || self.tabs.iter().filter(|t| t.document.id == id).count() != 1
        {
            return Err(stale());
        }
        if let Some(file) = self.catalog.standalone.get_mut(&id) {
            if self.catalog.files.contains_key(&id) {
                return Err(stale());
            }
            file.save(doc)?;
        } else {
            let project = self
                .project_id
                .filter(|_| self.catalog.files.contains_key(&id))
                .ok_or_else(|| AppError::new(ErrorCode::NoOpenCanvas, "Choose a new file"))?;
            if let Err(error) = self.projects()?.save_canvas(project, doc) {
                if error
                    .fields
                    .get("effect")
                    .is_some_and(|v| v == "file_replaced")
                {
                    self.catalog.repairs.insert(id, doc.clone());
                    self.set_dirty(index, true);
                }
                return Err(error);
            }
            self.after_project_save(id);
        }
        self.set_dirty(index, false);
        Ok(())
    }

    fn set_dirty(&mut self, index: usize, value: bool) {
        self.tabs[index].dirty = value;
        if index == self.active_tab {
            self.dirty = value;
        }
    }

    fn after_project_save(&mut self, id: DocumentId) {
        self.catalog.last_autosave.remove(&id);
        if let Some(project) = self.project_id
            && let Ok(assets) = self.projects().and_then(|s| s.list_assets(project))
        {
            self.catalog.assets = assets;
        }
    }

    pub(crate) fn repair_index(&mut self, id: DocumentId) -> AppResult<()> {
        let project = self.project_id.ok_or_else(stale)?;
        let index = self.tab_for(id).ok_or_else(stale)?;
        let saved = self.catalog.repairs.get(&id).ok_or_else(stale)?;
        let edited = self.tab_document(index).to_binary()? != saved.to_binary()?;
        self.projects()?.repair_canvas_index(project, saved)?;
        self.catalog.repairs.remove(&id);
        self.set_dirty(index, edited);
        self.after_project_save(id);
        Ok(())
    }
}

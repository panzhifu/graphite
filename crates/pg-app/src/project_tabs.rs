//! Project catalog and open views have separate lifetimes.
use crate::{
    app_state::{AppState, CreateKind},
    canvas_tab::CanvasTabSnapshot,
    seed::seed_document,
};
use pg_model::{Camera, Document, DocumentId, ProjectManifest};
use pg_storage::{DocumentStore, SqliteProjectStore};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(crate) struct Catalog {
    pub assets: Vec<pg_storage::AssetEntry>,
    pub exports: Vec<PathBuf>,
    pub files: BTreeMap<DocumentId, PathBuf>,
    pub folders: Vec<PathBuf>,
    pub expanded: BTreeSet<PathBuf>,
    pub selected: PathBuf,
    pub pending: BTreeSet<DocumentId>,
    pub last_autosave: BTreeMap<DocumentId, (u64, usize)>,
    pub width: f32,
    pub sidebar: bool,
    pub tree_open: bool,
    pub cameras: BTreeMap<DocumentId, Camera>,
}

fn title(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

impl Catalog {
    pub fn directory(&self) -> PathBuf {
        if self.folders.contains(&self.selected) {
            self.selected.clone()
        } else {
            self.selected.parent().unwrap_or(Path::new("")).to_owned()
        }
    }
    pub fn reveal(&mut self, id: DocumentId) {
        if let Some(path) = self.files.get(&id) {
            self.tree_open = true;
            self.selected = path.clone();
            self.expanded
                .extend(path.ancestors().skip(1).map(Path::to_path_buf));
        }
    }
    pub fn id_for(&self, path: &Path) -> Option<DocumentId> {
        self.files
            .iter()
            .find_map(|(&id, p)| (p == path).then_some(id))
    }
    pub fn unique_name(&self, folder: &Path, base: &str) -> String {
        let mut name = base.to_owned();
        let mut i = 2;
        while self
            .id_for(&folder.join(format!("{name}.graphite")))
            .is_some()
        {
            name = format!("{base} {i}");
            i += 1;
        }
        name
    }
}

impl AppState {
    pub fn tab_dirty(&self, index: usize) -> bool {
        self.tabs.get(index).is_some_and(|tab| {
            if index == self.active_tab {
                self.dirty
            } else {
                tab.dirty
            }
        })
    }
    pub fn dirty_tabs(&self) -> Vec<usize> {
        (0..self.tabs.len())
            .filter(|&i| self.tab_dirty(i))
            .collect()
    }
    pub fn tab_for(&self, id: DocumentId) -> Option<usize> {
        self.tabs.iter().position(|t| t.document.id == id)
    }
    pub fn try_save_tab(&mut self, index: usize) -> Result<(), String> {
        let Some(tab) = self.tabs.get(index) else {
            return Ok(());
        };
        let doc = if index == self.active_tab {
            &self.document
        } else {
            &tab.document
        };
        let id = doc.id;
        if let Some(project) = self.project_id {
            if self.catalog.pending.contains(&id) {
                return Err(
                    "Resolve the pending recovery snapshot before saving this canvas.".into(),
                );
            }
            self.project_store.save_canvas(project, doc)?;
            self.recovery_store().clear_recovery(project, id)?;
            self.catalog.pending.remove(&id);
            self.catalog.last_autosave.remove(&id);
            if let Ok(assets) = self.project_store.list_assets(project) {
                self.catalog.assets = assets;
            }
        } else {
            self.store.save(doc)?;
        }
        if index == self.active_tab {
            self.dirty = false;
        }
        self.tabs[index].dirty = false;
        Ok(())
    }
    pub fn resolve_tabs(&mut self, indices: &[usize], save: bool) -> Result<(), String> {
        for &i in indices {
            if save {
                self.try_save_tab(i)?;
            } else if let Some(project) = self.project_id
                && let Some(tab) = self.tabs.get(i)
            {
                let id = tab.document.id;
                self.recovery_store().clear_recovery(project, id)?;
                self.catalog.pending.remove(&id);
                self.catalog.last_autosave.remove(&id);
                self.tabs[i].dirty = false;
                if self.active_tab == i {
                    self.dirty = false;
                }
            }
        }
        Ok(())
    }

    pub fn attach_folder(
        &mut self,
        store: SqliteProjectStore,
        manifest: ProjectManifest,
        restore: bool,
    ) -> Result<(), String> {
        let files: BTreeMap<_, _> = store.canvas_files(manifest.id)?.into_iter().collect();
        let folders = store.folders()?;
        let settings = store
            .load_workspace()?
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .unwrap_or_default();
        let mut catalog = Catalog {
            assets: store.list_assets(manifest.id)?,
            exports: store.scan_exports()?,
            files,
            folders,
            width: settings["width"].as_f64().unwrap_or(250.) as f32,
            sidebar: settings["sidebar"].as_bool().unwrap_or(true),
            tree_open: true,
            ..Default::default()
        };
        if let Some(entries) = settings["expanded"].as_array() {
            catalog
                .expanded
                .extend(entries.iter().filter_map(|v| v.as_str().map(PathBuf::from)));
        }
        let mut ids = vec![];
        if restore && let Some(tabs) = settings["tabs"].as_array() {
            for tab in tabs {
                if let Some(id) = tab["id"].as_str().and_then(|v| DocumentId::parse(v).ok())
                    && catalog.files.contains_key(&id)
                    && !ids.contains(&id)
                {
                    ids.push(id);
                    if let Ok(camera) = serde_json::from_value::<Camera>(tab["camera"].clone())
                        && camera.scale > pg_model::Fixed::ZERO
                    {
                        catalog.cameras.insert(id, camera);
                    }
                }
            }
        } else if let Some(&first) = manifest
            .active_canvas
            .as_ref()
            .filter(|id| catalog.files.contains_key(id))
            .or_else(|| manifest.canvas_ids.first())
        {
            ids.push(first);
        }
        let active = settings["active"]
            .as_str()
            .and_then(|v| DocumentId::parse(v).ok());
        let mut tabs = Vec::new();
        for id in ids {
            let mut doc = store.load_canvas(manifest.id, id)?;
            doc.set_local_actor(self.actor);
            tabs.push(make_tab(
                doc,
                title(&catalog.files[&id]),
                catalog.cameras.get(&id).cloned().unwrap_or_default(),
            ));
        }
        let root = store.folder_root().ok_or("Missing project folder")?;
        let recovery = pg_storage::AutosaveStore::new(root.join(".graphite/recovery"));
        catalog.pending = recovery
            .list_recovery()?
            .into_iter()
            .filter(|e| e.project == manifest.id && catalog.files.contains_key(&e.canvas))
            .map(|e| e.canvas)
            .collect();
        self.project_store = store;
        self.project_id = Some(manifest.id);
        self.project = Some(manifest);
        self.catalog = catalog;
        self.tabs = tabs;
        self.active_tab = self
            .tabs
            .iter()
            .position(|t| Some(t.document.id) == active)
            .unwrap_or_default();
        if let Some(tab) = self.tabs.get(self.active_tab).cloned() {
            tab.restore_into(self);
            self.catalog.reveal(self.document.id);
        } else {
            self.document = seed_document().0;
            self.reset_canvas_state();
        }
        self.catalog.tree_open = settings["tree_open"].as_bool().unwrap_or(true);
        self.show_welcome = false;
        self.internal_clipboard = None;
        Ok(())
    }

    pub fn persist_workspace(&self) -> Result<(), String> {
        if self.project_store.folder_root().is_none() || self.show_welcome {
            return Ok(());
        }
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let camera = if i == self.active_tab {
                    &self.camera
                } else {
                    &t.camera
                };
                serde_json::json!({"id":t.document.id.to_string(),"camera":camera})
            })
            .collect();
        let json = serde_json::json!({"tabs":tabs,"active":self.document.id.to_string(),"width":self.catalog.width,"sidebar":self.catalog.sidebar,"tree_open":self.catalog.tree_open,"expanded":self.catalog.expanded});
        self.project_store.save_workspace(&json.to_string())
    }
    pub fn refresh_project(&mut self) -> Result<(), String> {
        let manifest = self.project_store.refresh_folder()?;
        let files: BTreeMap<_, _> = self
            .project_store
            .canvas_files(manifest.id)?
            .into_iter()
            .collect();
        let folders = self.project_store.folders()?;
        for tab in &mut self.tabs {
            if let Some(p) = files.get(&tab.document.id) {
                tab.title = title(p);
            }
        }
        if let Some(tab) = self.tabs.get(self.active_tab) {
            self.document_title = tab.title.clone();
        }
        self.catalog.assets = self.project_store.list_assets(manifest.id)?;
        self.catalog.exports = self.project_store.scan_exports()?;
        self.catalog.files = files;
        self.catalog.folders = folders;
        self.project = Some(manifest);
        Ok(())
    }
    pub fn open_canvas(&mut self, id: DocumentId) -> Result<(), String> {
        if let Some(i) = self.tab_for(id) {
            self.switch_tab(i);
        } else {
            let doc = self
                .project_store
                .load_canvas(self.project_id.ok_or("No project")?, id)?;
            self.show_document(doc, false)?;
        }
        self.catalog.reveal(id);
        Ok(())
    }
    fn show_document(&mut self, mut doc: Document, dirty: bool) -> Result<(), String> {
        let id = doc.id;
        let name = title(self.catalog.files.get(&id).ok_or("Missing canvas")?);
        self.sync_active();
        doc.set_local_actor(self.actor);
        let mut tab = make_tab(
            doc,
            name,
            self.catalog.cameras.get(&id).cloned().unwrap_or_default(),
        );
        tab.dirty = dirty;
        if let Some(i) = self.tab_for(id) {
            self.tabs[i] = tab.clone();
            self.active_tab = i;
        } else {
            self.active_tab = self.tabs.len();
            self.tabs.push(tab.clone());
        }
        tab.restore_into(self);
        self.catalog.reveal(id);
        Ok(())
    }
    pub fn recover_selected(&mut self, ids: &BTreeSet<DocumentId>) -> Result<(), String> {
        let project = self.project_id.ok_or("No project")?;
        let store = self.recovery_store();
        let mut docs = Vec::new();
        for &id in ids {
            if !self.catalog.pending.contains(&id)
                || self.tab_for(id).is_some_and(|i| self.tab_dirty(i))
            {
                return Err("Canvas changed".into());
            }
            docs.push(store.load_recovery(project, id)?);
        }
        for doc in docs {
            self.catalog.pending.remove(&doc.id);
            self.show_document(doc, true)?;
        }
        Ok(())
    }
    pub fn add_file(&mut self, path: &Path, copy: Option<&Document>) -> Result<(), String> {
        let project = self.project_id.ok_or("No project")?;
        let doc = if let Some(source) = copy {
            self.project_store.copy_canvas_as(project, source, path)?
        } else {
            let (mut doc, _) = seed_document();
            doc.set_local_actor(self.actor);
            self.project_store.add_named_canvas(project, &doc, path)?;
            doc
        };
        self.refresh_project()?;
        self.show_document(doc, false)
    }
    #[cfg(test)]
    pub fn reorder(&mut self, from: usize, to: usize) {
        if from == to || from >= self.tabs.len() || to >= self.tabs.len() {
            return;
        }
        self.sync_active();
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active_tab = self.tab_for(self.document.id).unwrap_or_default();
    }
}
fn make_tab(document: Document, title: String, camera: Camera) -> CanvasTabSnapshot {
    CanvasTabSnapshot {
        document,
        history: Default::default(),
        selection: Default::default(),
        tool: Default::default(),
        create_kind: CreateKind::None,
        camera,
        title,
        dirty: false,
    }
}

impl AppState {
    pub fn place_asset(&mut self, asset: pg_model::AssetRef) -> Result<(), String> {
        use pg_storage::AssetKind;
        let kind = match AssetKind::from_mime(&asset.mime) {
            AssetKind::Image => crate::node_registry::IMAGE,
            AssetKind::Audio => crate::node_registry::MEDIA_AUDIO,
            AssetKind::Video => crate::node_registry::MEDIA_VIDEO,
            AssetKind::Other => return Ok(()),
        };
        let bytes = self
            .project_store
            .get_asset(self.project_id.ok_or("No project")?, &asset)?;
        self.document.assets_mut().put(&asset.mime, &bytes);
        let id = self.create_media_node(
            pg_model::KindId::from_u128(kind),
            &asset.hash,
            &asset.mime,
            self.camera.center,
            None,
        );
        if !self.document.nodes().contains(id) {
            return Err("Media creation failed".into());
        }
        self.selection.select(id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_state::tests::test_state;
    use pg_model::Point2D;

    #[test]
    fn folder_project_multiple_tabs_save_restore_and_close_without_deleting() {
        let mut s = test_state();
        s.create_project("画布管理").unwrap();
        let first = s.document.id;
        s.create_default_shape_at(Point2D::ORIGIN);
        s.camera.center = Point2D::from_f64(37., 91.);
        s.project_store
            .create_folder_in(Path::new("第一章"))
            .unwrap();
        s.add_file(Path::new("第一章/第二幕.graphite"), None)
            .unwrap();
        let second = s.document.id;
        s.create_default_shape_at(Point2D::from_f64(20., 10.));
        assert_eq!(s.dirty_tabs(), [0, 1]);
        s.close_tab(0);
        assert_eq!(s.tabs.len(), 2);
        s.autosave_all().unwrap();
        assert_eq!(s.recovery_store().list_recovery().unwrap().len(), 2);
        s.persist_workspace().unwrap();
        let root = s.project_store.folder_root().unwrap().to_owned();
        drop(s);
        let mut s = test_state();
        let (store, m) = SqliteProjectStore::open_folder(&root).unwrap();
        s.attach_folder(store, m, true).unwrap();
        assert_eq!(s.tabs.len(), 2);
        assert_eq!(s.document.id, second);
        assert_eq!(s.catalog.pending.len(), 2);
        assert!(s.document.nodes().is_empty());
        let pending = s.catalog.pending.clone();
        s.recover_selected(&pending).unwrap();
        assert_eq!(s.dirty_tabs(), [0, 1]);
        s.resolve_tabs(&[0, 1], true).unwrap();
        assert!(s.recovery_store().list_recovery().unwrap().is_empty());
        s.open_canvas(first).unwrap();
        assert_eq!(s.camera.center, Point2D::from_f64(37., 91.));
        assert_eq!(s.tabs.len(), 2);
        s.close_tab(1);
        s.close_tab(0);
        assert_eq!(s.tab_count(), 0);
        assert_eq!(s.catalog.files.len(), 2);
        s.open_canvas(second).unwrap();
        assert_eq!(s.document.nodes().len(), 1);
        assert_eq!(s.document_title, "第二幕");
        s.persist_workspace().unwrap();
        s.open_project(s.project_id.unwrap()).unwrap();
        assert_eq!(s.tabs.len(), 1);
        assert_eq!(s.document.id, second);
        assert_eq!(s.document.nodes().len(), 1);
    }
    #[test]
    fn failed_save_preserves_dirty_and_snapshot() {
        let mut s = test_state();
        s.create_project("保护测试").unwrap();
        s.create_default_shape_at(Point2D::ORIGIN);
        s.autosave_all().unwrap();
        let path = s.catalog.files[&s.document.id].clone();
        s.project_store.trash_entry(&path).unwrap();
        assert!(s.try_save_tab(0).is_err());
        assert!(s.dirty);
        assert_eq!(s.recovery_store().list_recovery().unwrap().len(), 1);
        s.close_tab(0);
        assert_eq!(s.tabs.len(), 1);
    }
    #[test]
    fn folder_tree_move_duplicate_and_empty_project() {
        let mut s = test_state();
        let (store, manifest) =
            SqliteProjectStore::create_folder(s.project_store.projects_root(), "空项目").unwrap();
        s.attach_folder(store, manifest, true).unwrap();
        assert!(s.tabs.is_empty());
        s.add_file(Path::new("甲.graphite"), None).unwrap();
        let id = s.document.id;
        s.project_store.create_folder_in(Path::new("章节")).unwrap();
        s.project_store
            .move_entry(Path::new("甲.graphite"), Path::new("章节/乙.graphite"))
            .unwrap();
        s.refresh_project().unwrap();
        assert_eq!(s.document_title, "乙");
        s.create_default_shape_at(Point2D::ORIGIN);
        s.try_save_tab(0).unwrap();
        s.add_file(Path::new("副本.graphite"), Some(&s.document.clone()))
            .unwrap();
        assert_ne!(s.document.id, id);
        assert_eq!(s.document.nodes().len(), 1);
        s.reorder(1, 0);
        assert_eq!(s.active_tab, 0);
        s.open_canvas(id).unwrap();
        assert_eq!(s.active_tab, 1);
        assert_eq!(s.catalog.files.len(), 2);
    }
}

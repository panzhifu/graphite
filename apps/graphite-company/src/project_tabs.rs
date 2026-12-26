//! Project catalog and open views have separate lifetimes.
use crate::{
    app_state::{AppState, CreateKind},
    canvas_tab::CanvasTabSnapshot,
    seed::seed_document,
};
use pg_error::{AppError, AppResult, ErrorCode};
use pg_model::{Camera, Document, DocumentId, ProjectManifest};
use pg_storage::SqliteProjectStore;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(crate) struct Catalog {
    pub assets: Vec<pg_storage::AssetEntry>,
    pub exports: Vec<PathBuf>,
    pub standalone: BTreeMap<DocumentId, pg_storage::CanvasFile>,
    pub repairs: BTreeMap<DocumentId, Document>,
    pub files: BTreeMap<DocumentId, PathBuf>,
    pub folders: Vec<PathBuf>,
    pub expanded: BTreeSet<PathBuf>,
    pub selected: PathBuf,
    pub last_autosave: BTreeMap<DocumentId, u64>,
    pub width: f32,
    pub sidebar: bool,
    pub tree_open: bool,
    pub cameras: BTreeMap<DocumentId, Camera>,
}

pub(crate) fn title(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

impl Catalog {
    pub fn forget(&mut self, id: DocumentId) {
        self.standalone.remove(&id);
        self.last_autosave.remove(&id);
        self.repairs.remove(&id);
    }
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
    pub fn resolve_tabs(&mut self, indices: &[usize], save: bool) -> AppResult<()> {
        if indices.iter().any(|&i| {
            self.tabs
                .get(i)
                .is_none_or(|tab| self.catalog.repairs.contains_key(&tab.document.id))
        }) {
            return Err(AppError::new(
                ErrorCode::StaleData,
                "Confirm index repair first",
            ));
        }
        for &i in indices {
            if save {
                self.try_save_tab(i)?;
            } else if let Some(tab) = self.tabs.get(i) {
                let id = tab.document.id;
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
    ) -> AppResult<()> {
        self.attach_folder_at(store, manifest, restore, None)
    }

    pub(crate) fn attach_folder_at(
        &mut self,
        store: SqliteProjectStore,
        manifest: ProjectManifest,
        restore: bool,
        target: Option<(DocumentId, &Path)>,
    ) -> AppResult<()> {
        if !self.catalog.repairs.is_empty() {
            return Err(AppError::new(
                ErrorCode::StaleData,
                "Confirm index repair first",
            ));
        }
        let files: BTreeMap<_, _> = store.canvas_files(manifest.id)?.into_iter().collect();
        if let Some((id, path)) = target
            && files.get(&id).map(PathBuf::as_path) != Some(path)
        {
            return Err(AppError::new(
                ErrorCode::StaleData,
                "home canvas is no longer available",
            ));
        }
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
        } else if target.is_none()
            && let Some(&first) = manifest
                .active_canvas
                .as_ref()
                .filter(|id| catalog.files.contains_key(id))
                .or_else(|| manifest.canvas_ids.first())
        {
            ids.push(first);
        }
        if let Some((id, _)) = target
            && !ids.contains(&id)
        {
            ids.push(id);
        }
        let active = target.map(|(id, _)| id).or_else(|| {
            settings["active"]
                .as_str()
                .and_then(|v| DocumentId::parse(v).ok())
        });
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
        self.project_store = Some(store);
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
            self.catalog.reveal(self.engine.document().id);
        } else {
            self.engine.replace_document(seed_document().0);
            self.reset_canvas_state();
            self.event_cursor = None;
            self.event_feed.clear();
            self.last_event_change_count = 0;
        }
        self.catalog.tree_open = settings["tree_open"].as_bool().unwrap_or(true);
        self.show_welcome = false;
        self.internal_clipboard = None;
        Ok(())
    }

    pub fn persist_workspace(&self) -> AppResult<()> {
        if self.project_id.is_none() || self.show_welcome {
            return Ok(());
        }
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| self.catalog.files.contains_key(&t.document.id))
            .map(|(i, t)| {
                let camera = if i == self.active_tab {
                    &self.camera
                } else {
                    &t.camera
                };
                serde_json::json!({"id":t.document.id.to_string(),"camera":camera})
            })
            .collect();
        let json = serde_json::json!({"tabs":tabs,"active":self.catalog.files.contains_key(&self.engine.document().id).then(||self.engine.document().id.to_string()),"width":self.catalog.width,"sidebar":self.catalog.sidebar,"tree_open":self.catalog.tree_open,"expanded":self.catalog.expanded});
        self.projects()?.save_workspace(&json.to_string())
    }
    pub fn refresh_project(&mut self) -> AppResult<()> {
        let manifest = self.projects()?.refresh_folder()?;
        let files: BTreeMap<_, _> = self
            .projects()?
            .canvas_files(manifest.id)?
            .into_iter()
            .collect();
        let folders = self.projects()?.folders()?;
        if files
            .keys()
            .any(|id| self.catalog.standalone.contains_key(id))
        {
            return Err(AppError::new(
                ErrorCode::StaleData,
                "Duplicate canvas identity",
            ));
        }
        for tab in &mut self.tabs {
            if let Some(p) = files.get(&tab.document.id) {
                tab.title = title(p);
            }
        }
        if let Some(tab) = self.tabs.get(self.active_tab) {
            self.document_title = tab.title.clone();
        }
        self.catalog.assets = self.projects()?.list_assets(manifest.id)?;
        self.catalog.exports = self.projects()?.scan_exports()?;
        self.catalog.files = files;
        self.catalog.folders = folders;
        self.project = Some(manifest);
        Ok(())
    }
    pub fn open_canvas(&mut self, id: DocumentId) -> AppResult<()> {
        if !self.catalog.files.contains_key(&id) || self.catalog.standalone.contains_key(&id) {
            return Err(AppError::new(ErrorCode::StaleData, "Not a project canvas"));
        }
        if let Some(i) = self.tab_for(id) {
            self.switch_tab(i);
        } else {
            let project = self
                .project_id
                .ok_or_else(|| AppError::new(ErrorCode::NoOpenCanvas, "no project open"))?;
            let doc = self.projects()?.load_canvas(project, id)?;
            self.show_document(doc, false)?;
        }
        self.catalog.reveal(id);
        Ok(())
    }
    fn show_document(&mut self, mut doc: Document, dirty: bool) -> AppResult<()> {
        let id = doc.id;
        let name = title(self.catalog.files.get(&id).ok_or_else(|| {
            AppError::new(
                ErrorCode::ProjectNotFound,
                "canvas is not registered in project",
            )
            .with_field("canvas", id.to_string())
        })?);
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
    pub fn add_file(&mut self, path: &Path, copy: Option<&Document>) -> AppResult<()> {
        let project = self
            .project_id
            .ok_or_else(|| AppError::new(ErrorCode::NoOpenCanvas, "no project open"))?;
        let doc = if let Some(source) = copy {
            self.projects()?.copy_canvas_as(project, source, path)?
        } else {
            let (mut doc, _) = seed_document();
            doc.set_local_actor(self.actor);
            self.projects()?.add_named_canvas(project, &doc, path)?;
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
        self.active_tab = self.tab_for(self.engine.document().id).unwrap_or_default();
    }
}
pub(crate) fn make_tab(document: Document, title: String, camera: Camera) -> CanvasTabSnapshot {
    CanvasTabSnapshot {
        document: crate::mindmap::attach(document),
        history: Default::default(),
        selection: Default::default(),
        tool: Default::default(),
        create_kind: CreateKind::None,
        camera,
        title,
        dirty: false,
        event_cursor: None,
        event_feed: Vec::new(),
        last_event_change_count: 0,
    }
}

impl AppState {
    pub fn place_asset(&mut self, asset: pg_model::AssetRef) -> AppResult<()> {
        use pg_storage::AssetKind;
        let kind = match AssetKind::from_mime(&asset.mime) {
            AssetKind::Image => crate::node_registry::IMAGE,
            AssetKind::Audio => crate::node_registry::MEDIA_AUDIO,
            AssetKind::Video => crate::node_registry::MEDIA_VIDEO,
            AssetKind::Other => return Ok(()),
        };
        let project = self
            .project_id
            .ok_or_else(|| AppError::new(ErrorCode::NoOpenCanvas, "no project open"))?;
        if !self.catalog.files.contains_key(&self.engine.document().id) {
            return Err(AppError::new(
                ErrorCode::NoOpenCanvas,
                "No active project canvas",
            ));
        }
        let bytes = self.projects()?.get_asset(project, &asset)?;
        self.engine.put_asset(&asset.mime, &bytes);
        let id = self.create_media_node(
            pg_model::KindId::from_u128(kind),
            &asset.hash,
            &asset.mime,
            self.camera.center,
            None,
        );
        if !self.engine.nodes().contains(id) {
            return Err(AppError::operation_failed("media node creation failed"));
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
        let first = s.engine.document().id;
        s.create_default_shape_at(Point2D::ORIGIN);
        s.camera.center = Point2D::from_f64(37., 91.);
        s.projects()
            .unwrap()
            .create_folder_in(Path::new("第一章"))
            .unwrap();
        s.add_file(Path::new("第一章/第二幕.graphite"), None)
            .unwrap();
        let second = s.engine.document().id;
        s.create_default_shape_at(Point2D::from_f64(20., 10.));
        assert_eq!(s.dirty_tabs(), [0, 1]);
        s.close_tab(0);
        assert_eq!(s.tabs.len(), 2);
        s.resolve_tabs(&[0, 1], true).unwrap();
        s.persist_workspace().unwrap();
        let root = s.projects().unwrap().folder_root().unwrap().to_owned();
        drop(s);
        let mut s = test_state();
        let (store, m) = SqliteProjectStore::open_folder(&root).unwrap();
        s.attach_folder(store, m, true).unwrap();
        assert_eq!(s.tabs.len(), 2);
        assert_eq!(s.engine.document().id, second);
        assert_eq!(s.engine.nodes().len(), 1);
        s.open_canvas(first).unwrap();
        assert_eq!(s.camera.center, Point2D::from_f64(37., 91.));
        assert_eq!(s.tabs.len(), 2);
        s.close_tab(1);
        s.close_tab(0);
        assert_eq!(s.tab_count(), 0);
        assert_eq!(s.catalog.files.len(), 2);
        s.open_canvas(second).unwrap();
        assert_eq!(s.engine.nodes().len(), 1);
        assert_eq!(s.document_title, "第二幕");
        s.persist_workspace().unwrap();
        s.open_project(s.project_id.unwrap()).unwrap();
        assert_eq!(s.tabs.len(), 1);
        assert_eq!(s.engine.document().id, second);
        assert_eq!(s.engine.nodes().len(), 1);
    }
    #[test]
    fn failed_save_preserves_dirty_state() {
        let mut s = test_state();
        s.create_project("保护测试").unwrap();
        s.create_default_shape_at(Point2D::ORIGIN);
        let path = s.catalog.files[&s.engine.document().id].clone();
        s.projects().unwrap().trash_entry(&path).unwrap();
        assert!(s.try_save_tab(0).is_err());
        assert!(s.dirty);
        s.close_tab(0);
        assert_eq!(s.tabs.len(), 1);
    }
    #[test]
    fn folder_tree_move_duplicate_and_empty_project() {
        let mut s = test_state();
        let (store, manifest) =
            SqliteProjectStore::create_folder(s.projects().unwrap().projects_root(), "空项目")
                .unwrap();
        s.attach_folder(store, manifest, true).unwrap();
        assert!(s.tabs.is_empty());
        s.add_file(Path::new("甲.graphite"), None).unwrap();
        let id = s.engine.document().id;
        s.projects()
            .unwrap()
            .create_folder_in(Path::new("章节"))
            .unwrap();
        s.projects()
            .unwrap()
            .move_entry(Path::new("甲.graphite"), Path::new("章节/乙.graphite"))
            .unwrap();
        s.refresh_project().unwrap();
        assert_eq!(s.document_title, "乙");
        s.create_default_shape_at(Point2D::ORIGIN);
        s.try_save_tab(0).unwrap();
        s.add_file(
            Path::new("副本.graphite"),
            Some(&s.engine.document().clone()),
        )
        .unwrap();
        assert_ne!(s.engine.document().id, id);
        assert_eq!(s.engine.nodes().len(), 1);
        s.reorder(1, 0);
        assert_eq!(s.active_tab, 0);
        s.open_canvas(id).unwrap();
        assert_eq!(s.active_tab, 1);
        assert_eq!(s.catalog.files.len(), 2);
    }
}

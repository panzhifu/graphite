#[cfg(test)]
mod tests;
mod view;

use crate::workspace::{Workspace, operations::canvas_path};
use gpui_kit::{Context, Window};
use pg_config::RecentProjectRef;
use pg_model::{DocumentId, ProjectId, ProjectManifest};
use pg_storage::SqliteProjectStore;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

#[derive(Default)]
pub(crate) struct HomeCanvases {
    project: Option<Rc<RecentProjectRef>>,
    files: Vec<(DocumentId, PathBuf)>,
    error: Option<String>,
}

#[derive(Clone)]
pub(crate) struct CanvasTarget {
    project: Rc<RecentProjectRef>,
    pub(crate) id: DocumentId,
    pub(crate) path: PathBuf,
}

#[derive(Clone, Copy)]
pub(crate) enum Edit {
    Rename,
    Copy,
    Trash,
}

fn open_project(
    project: &RecentProjectRef,
) -> Result<(SqliteProjectStore, ProjectManifest), String> {
    let root = Path::new(&project.path);
    let changed = crate::i18n::ui().home_canvas_changed;
    if !root.is_absolute() || root.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(changed.into());
    }
    let id = ProjectId::parse(&project.id).map_err(|_| changed)?;
    let (store, manifest) = SqliteProjectStore::open_folder(root)?;
    if manifest.id != id || store.folder_root() != Some(root) {
        return Err(changed.into());
    }
    Ok((store, manifest))
}

impl CanvasTarget {
    pub(crate) fn open(&self) -> Result<(SqliteProjectStore, ProjectManifest), String> {
        let (store, manifest) = open_project(&self.project)?;
        if !store
            .canvas_files(manifest.id)?
            .iter()
            .any(|(id, path)| *id == self.id && path == &self.path)
        {
            return Err(crate::i18n::ui().home_canvas_changed.into());
        }
        Ok((store, manifest))
    }

    fn apply(&self, edit: Edit, name: &str) -> Result<(), String> {
        let (store, project) = self.open()?;
        let destination = || canvas_path(self.path.parent().unwrap_or(Path::new("")), name);
        match edit {
            Edit::Trash => store.trash_entry(&self.path),
            Edit::Rename => store.move_entry(&self.path, &destination()?),
            Edit::Copy => {
                let dest = destination()?;
                let source = store.load_canvas(project.id, self.id)?;
                store.copy_canvas_as(project.id, &source, &dest)?;
                Ok(())
            }
        }
    }
}

impl HomeCanvases {
    fn load(project: &RecentProjectRef) -> Self {
        let result =
            open_project(project).and_then(|(store, manifest)| store.canvas_files(manifest.id));
        let mut list = Self {
            project: Some(Rc::new(project.clone())),
            ..Self::default()
        };
        match result {
            Ok(mut files) => {
                files.sort_by(|a, b| a.1.cmp(&b.1));
                list.files = files;
            }
            Err(error) => list.error = Some(error),
        }
        list
    }

    fn update_count(&self, recent: &mut [RecentProjectRef]) -> bool {
        let Some(project) = &self.project else {
            return false;
        };
        if self.error.is_none()
            && let Some(item) = recent
                .iter_mut()
                .find(|p| p.path == project.path && p.id == project.id)
            && item.canvases != self.files.len()
        {
            item.canvases = self.files.len();
            return true;
        }
        false
    }

    pub(crate) fn initial_name(&self, target: &CanvasTarget, edit: Edit) -> String {
        let stem = target
            .path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy();
        if !matches!(edit, Edit::Copy) {
            return stem.into_owned();
        }
        let base = format!("{stem} {}", crate::i18n::ui().copy_suffix);
        let mut name = base.clone();
        let mut n = 2;
        let exists = |name: &str| {
            let candidate = target.path.with_file_name(format!("{name}.graphite"));
            self.files
                .binary_search_by(|(_, path)| path.cmp(&candidate))
                .is_ok()
        };
        while exists(&name) {
            name = format!("{base} {n}");
            n += 1;
        }
        name
    }
}

impl Workspace {
    pub(crate) fn load_home_canvases(
        &mut self,
        project: &RecentProjectRef,
        cx: &mut Context<Self>,
    ) {
        self.home_canvases = HomeCanvases::load(project);
        if self
            .home_canvases
            .update_count(&mut self.config.recent_projects)
        {
            self.error = self.persist_preferences().err();
        }
        cx.notify();
    }

    pub(crate) fn confirm_home_canvas(
        &mut self,
        target: CanvasTarget,
        edit: Edit,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.state.read(cx).show_welcome
            || self.home_canvases.project.as_ref() != Some(&target.project)
        {
            self.error = Some(crate::i18n::ui().home_canvas_changed.into());
            cx.notify();
            return;
        }
        let result = target.apply(edit, name);
        if result.is_ok() {
            self.cancel_modal(window, cx);
            self.canvas_search
                .update(cx, |input, ctx| input.set_value("", window, ctx));
        }
        self.load_home_canvases(&target.project, cx);
        if let Err(error) = result {
            self.error = Some(error);
        }
    }
}

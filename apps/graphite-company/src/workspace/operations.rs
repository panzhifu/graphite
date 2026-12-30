use super::*;
use crate::{
    home_canvases::{CanvasTarget, Edit},
    ui_error::{UiError, no_open_canvas},
};
use pg_error::{AppError, AppResult, ErrorCode};
use pg_model::{DocumentId, ProjectManifest};
use pg_storage::SqliteProjectStore;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Screen {
    Home,
    Recent,
    Favorites,
}

#[derive(Clone)]
pub(crate) enum Action {
    Exit,
    Home,
    Open(PathBuf),
    OpenCanvas(CanvasTarget),
    Create(PathBuf, String),
    Close(Vec<usize>),
    Trash(PathBuf),
}
#[derive(Clone)]
pub(crate) enum Dialog {
    EmployeeReference(DocumentId, pg_model::Point2D),
    HomeCanvas(CanvasTarget, Edit),
    Project,
    Canvas,
    Folder,
    Rename(PathBuf),
    Move(PathBuf),
    Copy(DocumentId),
    RenameProject,
    HomeRename(pg_config::RecentProjectRef),
    HomeDelete(pg_config::RecentProjectRef),
    Confirm(Action, Vec<(usize, DocumentId, u64)>),
    Trash(PathBuf),
    Settings,
    Shortcut(pg_shortcuts::Binding),
}
#[derive(Clone, Copy)]
pub(crate) enum Pick {
    Open,
    Parent,
    Asset,
    Import,
    DefaultDirectory,
    /// Pick a `.wasm` file to install as a plugin.
    Plugin,
}

pub(crate) fn canvas_path(dir: &Path, name: &str) -> AppResult<PathBuf> {
    let name = name.trim().strip_suffix(".graphite").unwrap_or(name.trim());
    if name.is_empty() || name.contains(['/', '\\']) {
        let mut error = AppError::new(ErrorCode::InvalidName, "invalid canvas name");
        if !name.is_empty() {
            error = error.with_field("file_name", name);
        }
        return Err(error);
    }
    Ok(dir.join(format!("{name}.graphite")))
}

impl Workspace {
    pub(crate) fn focus_body(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.canvas_focus_handle(cx).focus(window, cx);
    }
    pub(crate) fn apply_theme(&self, window: &Window, cx: &mut Context<Self>) {
        use gpui_kit::component::{Theme, ThemeMode};
        let mode = match self.config.appearance.theme.as_str() {
            "light" => ThemeMode::Light,
            "dark" => ThemeMode::Dark,
            _ => ThemeMode::from(window.appearance()),
        };
        if Theme::global(cx).mode != mode {
            Theme::change(mode, None, cx);
            crate::theme::tune_contrast(cx);
        }
    }
    pub(super) fn store_keys(&mut self, map: Keymap) -> AppResult<()> {
        let json = map.to_json()?;
        let prefs =
            pg_config::update(&pg_config::FileConfigStore::with_default_directory(), |c| {
                c.shortcuts.custom_bindings = Some(json)
            })?;
        self.config.shortcuts = prefs.shortcuts;
        self.keymap = map;
        self.pending_chord = None;
        Ok(())
    }
    pub(crate) fn persist_preferences(&mut self) -> AppResult<()> {
        let updated = save_preferences(
            &pg_config::FileConfigStore::with_default_directory(),
            &self.config,
        )?;
        self.config = updated;
        Ok(())
    }
    /// Persist the in-memory config and apply its live effects immediately.
    /// Called by every settings field on change so settings take effect and
    /// survive a restart without an explicit confirm button.
    pub(crate) fn apply_preferences(&mut self, cx: &mut gpui_kit::App) {
        self.error = self.persist_preferences().err().map(UiError::from);
        if self.error.is_some() {
            cx.refresh_windows();
            return;
        }
        let mode =
            crate::theme::mode_from_config(&self.config.appearance.theme, cx.window_appearance());
        crate::theme::apply_theme(&self.config.appearance.theme_variant, mode, cx);
        let editor = self.config.editor.clone();
        let workspace_prefs = self.config.workspace.clone();
        let font_size = self.config.appearance.font_size;
        self.state.update(cx, |s, ctx| {
            s.configure_editor(&editor);
            s.configure_appearance(font_size);
            s.preferences = workspace_prefs;
            ctx.notify();
        });
        cx.refresh_windows();
    }
    pub(crate) fn favorite(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Some(p) = self
            .config
            .recent_projects
            .iter_mut()
            .find(|p| p.path == path)
        {
            p.favorite = !p.favorite;
        }
        self.error = self.persist_preferences().err().map(UiError::from);
        cx.notify();
    }
    pub(crate) fn forget(&mut self, path: &str, cx: &mut Context<Self>) {
        self.config.recent_projects.retain(|p| p.path != path);
        self.error = self.persist_preferences().err().map(UiError::from);
        cx.notify();
    }
    pub(crate) fn remember(&mut self, cx: &Context<Self>) -> AppResult<()> {
        let s = self.state.read(cx);
        let Some(project) = &s.project else {
            return Ok(());
        };
        let Some(path) = s.projects()?.folder_root() else {
            return Ok(());
        };
        self.config.remember(pg_config::RecentProjectRef {
            id: project.id.to_string(),
            name: project.name.clone(),
            path: path.to_string_lossy().into_owned(),
            last_opened: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            canvases: s.catalog.files.len(),
            favorite: false,
        });
        self.persist_preferences()
    }
    pub(super) fn set_default_directory(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.config.workspace.default_directory.as_os_str() == path.as_os_str() {
            return;
        }
        self.config.workspace.default_directory = path;
        self.apply_preferences(cx);
    }

    pub(crate) fn choose(&mut self, pick: Pick, window: &mut Window, cx: &mut Context<Self>) {
        let files = matches!(pick, Pick::Asset | Pick::Import | Pick::Plugin);
        let paths = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files,
            directories: !files,
            multiple: false,
            prompt: None,
        });
        let project = self.state.read(cx).project_id;
        let canvas = self.state.read(cx).engine.document().id;
        cx.spawn_in(window, async move |this, cx| {
            let result = paths.await;
            let _ = this.update_in(cx, move |w, window, cx| {
                let selected = match result {
                    Ok(Ok(Some(paths))) => paths.into_iter().next(),
                    Ok(Ok(None)) => None,
                    Ok(Err(_)) | Err(_) => {
                        w.error = Some(UiError::local(ErrorCode::StorageIoError));
                        None
                    }
                };
                if let Some(path) = selected {
                    match pick {
                        Pick::Open => w.request(Action::Open(path), window, cx),
                        Pick::Parent => {
                            w.fields[1].update(cx, |v, ctx| {
                                v.set_value(path.to_string_lossy().into_owned(), window, ctx)
                            });
                        }
                        Pick::DefaultDirectory => {
                            if !matches!(w.form, Some(Dialog::Settings)) {
                                return;
                            }
                            w.fields[1].update(cx, |v, ctx| {
                                v.set_value(path.to_string_lossy().into_owned(), window, ctx)
                            });
                            w.set_default_directory(path, cx);
                        }
                        Pick::Asset | Pick::Import => {
                            if w.state.read(cx).project_id != project
                                || w.state.read(cx).engine.document().id != canvas
                                || w.form.is_some()
                            {
                                return;
                            }
                            w.sync_all_panes(cx);
                            let result = w.state.update(cx, |s, ctx| -> AppResult<()> {
                                if files && matches!(pick, Pick::Import) {
                                    let source = SqliteProjectStore::read_canvas_file(&path)?;
                                    let dir = s.catalog.directory();
                                    let base = path
                                        .file_stem()
                                        .and_then(|v| v.to_str())
                                        .unwrap_or("Canvas");
                                    let name = s.catalog.unique_name(&dir, base);
                                    s.add_file(&canvas_path(&dir, &name)?, Some(&source))?;
                                } else {
                                    let project = s
                                        .project_id
                                        .ok_or_else(|| no_open_canvas().into_app_error())?;
                                    if !s.tabs.is_empty()
                                        && !s.catalog.files.contains_key(&s.engine.document().id)
                                    {
                                        return Err(no_open_canvas().into_app_error());
                                    }
                                    let asset = s.projects()?.import_asset(project, &path)?;
                                    s.catalog.assets = s.projects()?.list_assets(project)?;
                                    if !s.tabs.is_empty() {
                                        s.place_asset(asset)?;
                                    }
                                }
                                ctx.notify();
                                Ok(())
                            });
                            w.error = result.err().map(UiError::from);
                            if w.error.is_none() {
                                w.present_tabs(window, cx);
                                w.error = w.remember(cx).err().map(UiError::from);
                            }
                        }
                        Pick::Plugin => {
                            let name = path
                                .file_stem()
                                .and_then(|value| value.to_str())
                                .unwrap_or("plugin")
                                .to_string();
                            w.state
                                .update(cx, |state, _| state.install_plugin(&path, &name));
                            w.error = w.state.read(cx).plugin_error.clone();
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(crate) fn save_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.read(cx).show_welcome || self.form.is_some() {
            return;
        }
        let s = self.state.read(cx);
        if s.needs_path(s.active_tab) {
            self.pick_save_as(window, cx);
            return;
        }
        self.sync_all_panes(cx);
        self.error = self
            .state
            .update(cx, |s, ctx| {
                ctx.notify();
                s.try_save_tab(s.active_tab)
            })
            .err()
            .map(|e| UiError::local(e.code));
        cx.notify();
    }
    pub(crate) fn save_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.read(cx).show_welcome || self.form.is_some() {
            return;
        }
        self.sync_all_panes(cx);
        let s = self.state.read(cx);
        if let Some(i) = s.dirty_tabs().into_iter().find(|&i| s.needs_path(i)) {
            self.state.update(cx, |s, _| s.switch_tab(i));
            self.present_tabs(window, cx);
            self.save_then(window, cx, Self::save_all);
            return;
        }
        self.error = self
            .state
            .update(cx, |s, ctx| {
                ctx.notify();
                s.resolve_tabs(&s.dirty_tabs(), true)
            })
            .err()
            .map(|e| UiError::local(e.code));
        self.apply_saved_flags(cx);
        cx.notify();
    }
    pub(crate) fn request(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.tab_menu = None;
        self.error = None;
        self.file_request += 1;
        self.sync_all_panes(cx);
        let s = self.state.read(cx);
        let dirty = action.changes(s);
        if !dirty.is_empty() {
            self.dialog(Dialog::Confirm(action, dirty), window, cx);
            return;
        }
        self.perform(action, window, cx);
    }
    fn perform(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let exiting = matches!(action, Action::Exit);
        match self.execute(action, window, cx) {
            Ok(()) => {
                if exiting {
                    return;
                }
                self.form = None;
                self.present_tabs(window, cx);
                self.search
                    .update(cx, |v, ctx| v.set_value("", window, ctx));
                self.focus_body(window, cx);
            }
            Err(error) => {
                self.present_tabs(window, cx);
                self.error = Some(UiError::local(error.code));
            }
        }
        cx.notify();
    }
    fn execute(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AppResult<()> {
        if !matches!(action, Action::Close(_) | Action::Trash(_))
            && let Err(e) = self.state.read(cx).persist_workspace()
        {
            // A missing project folder must not prevent reopening its new location.
            self.error = Some(UiError::from(e));
        }
        match action {
            Action::Exit => {
                self.exit_allowed = true;
                window.remove_window();
            }
            Action::Home => {
                self.state.update(cx, |s, ctx| {
                    s.show_welcome = true;
                    s.tabs.clear();
                    s.project = None;
                    s.project_id = None;
                    s.project_store = self.home_store.clone();
                    s.catalog = Default::default();
                    s.active_tab = 0;
                    s.engine.replace_document(crate::seed::seed_document().0);
                    s.reset_canvas_state();
                    s.event_cursor = None;
                    s.event_feed.clear();
                    s.last_event_change_count = 0;
                    ctx.notify();
                });
                self.screen = Screen::Home;
            }
            Action::Close(mut indices) => {
                indices.sort_unstable();
                indices.dedup();
                self.state.update(cx, |s, ctx| {
                    for i in indices.into_iter().rev() {
                        s.close_tab(i);
                    }
                    if !s.tabs.is_empty() {
                        s.catalog.reveal(s.engine.document().id);
                    }
                    ctx.notify();
                    s.persist_workspace()
                })?;
            }
            Action::Trash(path) => {
                self.state.update(cx, |s, ctx| -> AppResult<()> {
                    let affected: Vec<_> = s
                        .catalog
                        .files
                        .iter()
                        .filter(|(_, p)| p.starts_with(&path))
                        .map(|(&id, _)| id)
                        .collect();
                    s.projects()?.trash_entry(&path)?;
                    for id in affected {
                        if let Some(i) = s.tab_for(id) {
                            s.resolve_tabs(&[i], false)?;
                            s.close_tab(i);
                        }
                    }
                    s.catalog.selected = PathBuf::new();
                    ctx.notify();
                    s.refresh_project()
                })?;
                self.remember(cx)?;
            }
            Action::Open(path) => self.attach(SqliteProjectStore::open_folder(&path)?, None, cx)?,
            Action::OpenCanvas(target) => self.attach(target.open()?, Some(&target), cx)?,
            Action::Create(parent, name) => {
                let pair = SqliteProjectStore::create_folder(&parent, &name)?;
                if self.remember_parent {
                    self.config.workspace.default_directory = parent;
                }
                self.attach(pair, None, cx)?;
            }
        }
        Ok(())
    }
    fn attach(
        &mut self,
        (store, project): (SqliteProjectStore, ProjectManifest),
        target: Option<&CanvasTarget>,
        cx: &mut Context<Self>,
    ) -> AppResult<()> {
        self.state.update(cx, |s, ctx| {
            ctx.notify();
            let restore = self.config.workspace.restore_tabs;
            match target {
                Some(t) => s.attach_folder_at(store, project, restore, Some((t.id, &t.path))),
                None => s.attach_folder(store, project, restore),
            }
        })?;
        self.collapse_project();
        self.section = browser::Section::Files;
        self.info = None;
        self.error = self.remember(cx).err().map(UiError::from);
        Ok(())
    }
    pub(crate) fn answer(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Confirm(action, changes)) = self.form.clone() else {
            return;
        };
        self.sync_all_panes(cx);
        let s = self.state.read(cx);
        if action.changes(s) != changes {
            self.request(action, window, cx);
            return;
        }
        if !save && matches!(action, Action::Exit) {
            self.perform(action, window, cx);
            return;
        }
        let indices = changes.iter().map(|change| change.0).collect::<Vec<_>>();
        if indices.iter().any(|&i| {
            s.tabs
                .get(i)
                .is_none_or(|t| s.catalog.repairs.contains_key(&t.document.id))
        }) {
            self.error = Some(UiError::local(ErrorCode::StaleData));
            cx.notify();
            return;
        }
        if save && let Some(&i) = indices.iter().find(|&&i| s.needs_path(i)) {
            self.form = None;
            self.state.update(cx, |s, _| s.switch_tab(i));
            self.present_tabs(window, cx);
            self.save_then(window, cx, move |w, window, cx| {
                w.request(action, window, cx)
            });
            return;
        }
        if !save && matches!(action, Action::Trash(_)) {
            self.perform(action, window, cx);
            return;
        }
        if !save
            && matches!(
                action,
                Action::Open(_) | Action::OpenCanvas(_) | Action::Create(..)
            )
        {
            // Do not discard the source if the target cannot be opened.
            let s = self.state.read(cx);
            let previous = s
                .project_id
                .zip(s.recovery_store())
                .map(|(project, store)| {
                    (
                        project,
                        store,
                        indices
                            .iter()
                            .filter_map(|i| s.tabs.get(*i).map(|t| t.document.id))
                            .filter(|id| s.catalog.files.contains_key(id))
                            .collect::<Vec<_>>(),
                    )
                });
            self.perform(action, window, cx);
            if !matches!(self.form, Some(Dialog::Confirm(..)))
                && let Some((project, store, ids)) = previous
            {
                for id in ids {
                    if let Err(e) = store.clear_recovery(project, id) {
                        self.error = Some(UiError::from(e));
                        break;
                    }
                }
            }
            return;
        }
        let result = self.state.update(cx, |s, ctx| {
            ctx.notify();
            s.resolve_tabs(&indices, save)
        });
        self.apply_saved_flags(cx);
        if let Err(e) = result {
            self.error = Some(UiError::local(e.code));
            cx.notify();
            return;
        }
        self.perform(action, window, cx);
    }
    pub(crate) fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.form.clone() else {
            return;
        };
        self.error = None;
        let value = |i: usize| self.fields[i].read(cx).value().trim().to_owned();
        let name = value(0);
        if let Dialog::EmployeeReference(doc, center) = form {
            let Ok(employee) = graphite_company_model::EmployeeId::parse(&name) else {
                self.error = Some(UiError::local(ErrorCode::InvalidName));
                cx.notify();
                return;
            };
            let created = self.state.update(cx, |s, ctx| {
                if doc != s.engine.document().id || s.show_welcome || s.tabs.is_empty() {
                    return false;
                }
                let created = s.create_employee_reference(employee, center).is_some();
                ctx.notify();
                created
            });
            if created {
                self.cancel_modal(window, cx);
            } else {
                self.error = Some(UiError::local(ErrorCode::StaleData));
                cx.notify();
            }
            return;
        }
        if matches!(form, Dialog::Folder | Dialog::Rename(_))
            && (name.is_empty()
                || name.contains([std::path::MAIN_SEPARATOR, '/'])
                || name.contains(char::from(92)))
        {
            let error = UiError::local(ErrorCode::InvalidName);
            self.error = Some(if name.is_empty() {
                error
            } else {
                error.with_subject(name.clone())
            });
            cx.notify();
            return;
        }
        if matches!(form, Dialog::Project) {
            let parent = PathBuf::from(value(1));
            if !parent.is_absolute() {
                self.error = Some(UiError::local(ErrorCode::RequiredInput));
                cx.notify();
                return;
            }
            self.request(Action::Create(parent, name), window, cx);
            return;
        }
        match form {
            Dialog::HomeRename(project) => return self.rename_recent(project, &name, window, cx),
            Dialog::HomeDelete(project) => return self.delete_recent(project, window, cx),
            Dialog::HomeCanvas(target, edit) => {
                return self.confirm_home_canvas(target, edit, &name, window, cx);
            }
            _ => {}
        }
        if let Dialog::Trash(path) = form {
            self.request(Action::Trash(path), window, cx);
            return;
        }
        if matches!(form, Dialog::Confirm(..)) {
            self.answer(true, window, cx);
            return;
        }
        if let Dialog::Shortcut(binding) = form {
            let mut map = self.keymap.clone();
            let result = (|| -> AppResult<()> {
                let chord = name
                    .parse::<pg_shortcuts::Chord>()
                    .map_err(AppError::from)?;
                if chord.is_empty() || chord.0.len() > 2 {
                    return Err(AppError::new(
                        ErrorCode::InvalidShortcut,
                        "a shortcut must contain one or two key combinations",
                    ));
                }
                map.unbind(&binding.chord, &binding.context);
                map.bind(chord, binding.action, binding.context)?;
                self.store_keys(map)
            })();
            match result {
                Ok(()) => self.dialog(Dialog::Settings, window, cx),
                Err(e) => {
                    self.error = Some(UiError::from(e));
                    cx.notify();
                }
            }
            return;
        }
        if matches!(form, Dialog::Settings) {
            self.apply_preferences(cx);
        } else {
            self.sync_all_panes(cx);
            let result = self.state.update(cx, |s, ctx| -> AppResult<()> {
                ctx.notify();
                let dir = s.catalog.directory();
                match form {
                    Dialog::Canvas => {
                        s.add_file(&canvas_path(&dir, &name)?, None)?;
                    }
                    Dialog::Copy(id) => {
                        let source = if s.engine.document().id == id {
                            s.engine.document().clone()
                        } else if let Some(i) = s.tab_for(id) {
                            s.tabs[i].document.clone()
                        } else {
                            let project = s
                                .project_id
                                .ok_or_else(|| no_open_canvas().into_app_error())?;
                            s.projects()?.load_canvas(project, id)?
                        };
                        s.add_file(&canvas_path(&dir, &name)?, Some(&source))?;
                    }
                    Dialog::Folder => {
                        let path = dir.join(&name);
                        s.projects()?.create_folder_in(&path)?;
                        s.refresh_project()?;
                        s.catalog.tree_open = true;
                        s.catalog
                            .expanded
                            .extend(path.ancestors().map(Path::to_owned));
                        s.catalog.selected = path;
                    }
                    Dialog::RenameProject => s.project = Some(s.projects()?.rename_project(&name)?),
                    Dialog::Rename(ref from) | Dialog::Move(ref from) => {
                        let dest = if matches!(form, Dialog::Move(_)) {
                            let file = from.file_name().ok_or_else(|| {
                                AppError::new(ErrorCode::InvalidArgument, "missing file name")
                            })?;
                            PathBuf::from(&name).join(file)
                        } else if s.catalog.id_for(from).is_some() {
                            canvas_path(from.parent().unwrap_or(Path::new("")), &name)?
                        } else {
                            from.with_file_name(&name)
                        };
                        s.projects()?.move_entry(from, &dest)?;
                        s.refresh_project()?;
                        s.catalog.tree_open = true;
                        s.catalog
                            .expanded
                            .extend(dest.ancestors().skip(1).map(Path::to_owned));
                        s.catalog.selected = dest;
                    }
                    _ => {}
                }
                Ok(())
            });
            self.error = result.err().map(UiError::from);
            if self.error.is_none() {
                self.present_tabs(window, cx);
                self.cancel_modal(window, cx);
                self.error = self.remember(cx).err().map(UiError::from);
                cx.notify();
                return;
            }
        }
        if self.error.is_none() {
            self.cancel_modal(window, cx);
        }
        cx.notify();
    }
    pub(crate) fn cancel_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form = None;
        self.menu = None;
        self.tab_menu = None;
        self.error = None;
        self.info = None;
        self.focus_body(window, cx);
        cx.notify();
    }
}

fn save_preferences(
    store: &impl pg_config::ConfigStore,
    config: &pg_config::AppConfig,
) -> AppResult<pg_config::AppConfig> {
    pg_config::update(store, |c| {
        c.recent_projects.clone_from(&config.recent_projects);
        c.workspace.clone_from(&config.workspace);
        c.editor.clone_from(&config.editor);
        c.shortcuts.clone_from(&config.shortcuts);
        c.appearance.font_size = config.appearance.font_size;
        c.appearance.theme.clone_from(&config.appearance.theme);
        c.appearance
            .theme_variant
            .clone_from(&config.appearance.theme_variant);
        c.plugins.clone_from(&config.plugins);
        c.ai.clone_from(&config.ai);
        c.voice.clone_from(&config.voice);
        c.context.clone_from(&config.context);
    })
}

#[test]
fn context_policy_survives_preference_save_and_reload() {
    use pg_config::ConfigStore;
    let dir = std::env::temp_dir().join(format!("graphite-context-{}", DocumentId::new()));
    let store = pg_config::FileConfigStore::new(&dir);
    let mut config = store.load().unwrap();
    config.context.soft_limit_tokens = 64_000;
    config.context.threshold_percent = 75;
    config.context.keep_recent_tokens = 8_000;
    save_preferences(&store, &config).unwrap();
    let loaded = store.load().unwrap();
    assert_eq!(loaded.context.soft_limit_tokens, 64_000);
    assert_eq!(loaded.context.threshold_percent, 75);
    assert_eq!(loaded.context.keep_recent_tokens, 8_000);
    std::fs::remove_file(store.path()).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn font_size_survives_preference_save_and_reload() {
    use pg_config::ConfigStore;
    let dir = std::env::temp_dir().join(format!("graphite-font-{}", DocumentId::new()));
    let store = pg_config::FileConfigStore::new(&dir);
    let mut config = store.load().unwrap();
    config.appearance.font_size = 24;
    let updated = save_preferences(&store, &config).unwrap();
    assert_eq!(updated.appearance.font_size, 24);
    assert_eq!(store.load().unwrap().appearance.font_size, 24);
    std::fs::remove_file(store.path()).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn default_project_directory_survives_preference_save_and_reload() {
    use pg_config::ConfigStore;
    let dir = std::env::temp_dir().join(format!("graphite-directory-{}", DocumentId::new()));
    let store = pg_config::FileConfigStore::new(&dir);
    let mut config = store.load().unwrap();
    for path in [dir.join("设计项目 Graphite").join("画布"), PathBuf::new()] {
        config.workspace.default_directory.clone_from(&path);
        save_preferences(&store, &config).unwrap();
        assert_eq!(store.load().unwrap().workspace.default_directory, path);
    }
    std::fs::remove_file(store.path()).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

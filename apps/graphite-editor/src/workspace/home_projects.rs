use super::*;
use crate::ui_error::UiError;
use gpui_kit::{
    AnyElement,
    component::{
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
};
use pg_config::RecentProjectRef;
use pg_error::{AppError, AppResult, ErrorCode};
use pg_model::ProjectId;
use pg_storage::SqliteProjectStore;
use std::path::Path;

#[derive(Default)]
pub(super) struct HomeProjects {
    expanded: Option<String>,
    deleted: Vec<DeletedProject>,
}

struct DeletedProject {
    record: RecentProjectRef,
    index: usize,
    trashed: PathBuf,
}

fn unavailable(path: &str) -> AppError {
    AppError::new(ErrorCode::ProjectNotFound, "project folder is unavailable")
        .with_field("path", path)
}

fn location(path: &str) -> AppResult<&Path> {
    let root = Path::new(path);
    if !root.is_absolute()
        || root
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
        || !root.join(pg_storage::MANIFEST_FILE).is_file()
    {
        return Err(unavailable(path));
    }
    Ok(root)
}

fn rename_record(record: &mut RecentProjectRef, name: &str) -> AppResult<()> {
    let root = location(&record.path)?;
    let id = ProjectId::parse(&record.id).map_err(|_| unavailable(&record.path))?;
    let (store, manifest) = SqliteProjectStore::open_folder(root)?;
    if manifest.id != id {
        return Err(unavailable(&record.path));
    }
    record.name = store.rename_project(name)?.name;
    Ok(())
}

impl HomeProjects {
    fn delete(
        &mut self,
        records: &mut Vec<RecentProjectRef>,
        project: &RecentProjectRef,
    ) -> AppResult<()> {
        let index = records
            .iter()
            .position(|p| p.path == project.path && p.id == project.id)
            .ok_or_else(|| unavailable(&project.path))?;
        let id = ProjectId::parse(&project.id).map_err(|_| unavailable(&project.path))?;
        let trashed = SqliteProjectStore::trash_project_folder(location(&project.path)?, id)?;
        self.deleted.push(DeletedProject {
            record: records.remove(index),
            index,
            trashed,
        });
        self.expanded = None;
        Ok(())
    }

    fn undo(&mut self, records: &mut Vec<RecentProjectRef>) -> AppResult<()> {
        let Some(last) = self.deleted.last() else {
            return Ok(());
        };
        let record = &last.record;
        let id = ProjectId::parse(&record.id).map_err(|_| unavailable(&record.path))?;
        SqliteProjectStore::restore_project_folder(&last.trashed, Path::new(&record.path), id)?;
        records.retain(|p| p.path != record.path);
        records.insert(last.index.min(records.len()), record.clone());
        self.deleted.pop();
        Ok(())
    }
}

impl Workspace {
    pub(crate) fn open_recent(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        match location(path) {
            Ok(root) => self.request(Action::Open(root.to_owned()), window, cx),
            Err(e) => {
                self.error = Some(UiError::from(e));
                cx.notify();
            }
        }
    }

    pub(crate) fn reveal_project(&mut self, project: &RecentProjectRef, cx: &mut Context<Self>) {
        self.error = location(&project.path)
            .map(|root| cx.reveal_path(root))
            .err()
            .map(UiError::from);
        cx.notify();
    }

    pub(crate) fn collapse_project(&mut self) {
        self.home_projects.expanded = None;
    }

    pub(crate) fn project_expanded(&self, project: &RecentProjectRef) -> bool {
        self.home_projects.expanded.as_deref() == Some(&project.path)
    }

    pub(crate) fn toggle_project(
        &mut self,
        project: &RecentProjectRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.error = None;
        if self.project_expanded(project) {
            self.collapse_project();
        } else {
            self.canvas_search
                .update(cx, |input, ctx| input.set_value("", window, ctx));
            self.home_projects.expanded = Some(project.path.clone());
            self.load_home_canvases(project, cx);
            if let Err(e) = location(&project.path) {
                self.error = Some(UiError::from(e));
            }
        }
        cx.notify();
    }

    fn managing_project(&self, project: &RecentProjectRef, cx: &Context<Self>) -> bool {
        self.state.read(cx).show_welcome && self.project_expanded(project)
    }

    pub(super) fn rename_recent(
        &mut self,
        project: RecentProjectRef,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.managing_project(&project, cx) {
            return self.cancel_modal(window, cx);
        }
        let result = self
            .config
            .recent_projects
            .iter_mut()
            .find(|p| p.path == project.path && p.id == project.id)
            .ok_or_else(|| unavailable(&project.path))
            .and_then(|record| rename_record(record, name));
        self.finish_project_change(result, window, cx);
    }

    pub(super) fn delete_recent(
        &mut self,
        project: RecentProjectRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.managing_project(&project, cx) {
            return self.cancel_modal(window, cx);
        }
        let result = self
            .home_projects
            .delete(&mut self.config.recent_projects, &project);
        self.finish_project_change(result, window, cx);
    }

    fn finish_project_change(
        &mut self,
        result: AppResult<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.error = match result {
            Ok(()) => {
                self.cancel_modal(window, cx);
                self.persist_preferences().err().map(UiError::from)
            }
            Err(e) => Some(UiError::from(e)),
        };
        cx.notify();
    }

    pub(crate) fn project_undo_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let last = self.home_projects.deleted.last()?;
        let ui = crate::i18n::ui();
        Some(
            h_flex()
                .gap_2()
                .px_3()
                .py_1()
                .rounded_md()
                .bg(cx.theme().muted)
                .child(div().flex_1().min_w_0().truncate().text_sm().child(format!(
                    "{} · {}",
                    ui.home_project_deleted, last.record.name
                )))
                .child(
                    Button::new("undo-project-delete")
                        .ghost()
                        .child(ui.shortcut_action_undo)
                        .tooltip(last.record.path.clone())
                        .on_click(cx.listener(|w, _, _, cx| {
                            w.error = w
                                .home_projects
                                .undo(&mut w.config.recent_projects)
                                .and_then(|()| w.persist_preferences())
                                .err()
                                .map(UiError::from);
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("dismiss-project-delete")
                        .ghost()
                        .child("×")
                        .on_click(cx.listener(|w, _, _, cx| {
                            w.home_projects.deleted.pop();
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }

    pub(crate) fn project_management(
        &self,
        project: &RecentProjectRef,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ui = crate::i18n::ui();
        let reveal = project.path.clone();
        let forget = project.path.clone();
        let rename = project.clone();
        let delete = project.clone();
        v_flex()
            .flex_shrink_0()
            .w_full()
            .gap_2()
            .p_3()
            .rounded_md()
            .bg(cx.theme().muted.alpha(0.45))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("project-reveal")
                            .ghost()
                            .child(ui.home_project_reveal)
                            .on_click(cx.listener(move |w, _, _, cx| {
                                w.error = location(&reveal)
                                    .map(|root| cx.reveal_path(root))
                                    .err()
                                    .map(UiError::from);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("project-rename")
                            .ghost()
                            .child(ui.rename_project)
                            .on_click(cx.listener(move |w, _, window, cx| {
                                w.dialog(Dialog::HomeRename(rename.clone()), window, cx)
                            })),
                    )
                    .child(
                        Button::new("project-forget")
                            .ghost()
                            .child(ui.remove_from_list_only)
                            .on_click(cx.listener(move |w, _, _, cx| {
                                w.collapse_project();
                                w.forget(&forget, cx);
                            })),
                    )
                    .child(
                        Button::new("project-delete")
                            .ghost()
                            .child(
                                div()
                                    .text_color(cx.theme().danger)
                                    .child(ui.home_project_delete),
                            )
                            .on_click(cx.listener(move |w, _, window, cx| {
                                w.dialog(Dialog::HomeDelete(delete.clone()), window, cx)
                            })),
                    ),
            )
            .child(self.home_canvas_view(cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture() -> (PathBuf, RecentProjectRef) {
        let temp = std::env::temp_dir();
        #[cfg(not(windows))]
        let temp = temp.canonicalize().unwrap();
        let parent = temp.join(format!("graphite-home-{}", ProjectId::new()));
        fs::create_dir(&parent).unwrap();
        let (store, manifest) = SqliteProjectStore::create_folder(&parent, "项目 A").unwrap();
        let project = RecentProjectRef {
            id: manifest.id.to_string(),
            path: store.folder_root().unwrap().to_str().unwrap().to_owned(),
            name: manifest.name,
            last_opened: 42,
            favorite: true,
            canvases: 0,
        };
        (parent, project)
    }

    #[test]
    fn rename_changes_only_display_name_and_rejects_replaced_projects() {
        let (parent, mut project) = fixture();
        let original = project.clone();
        project.id = ProjectId::new().to_string();
        assert!(rename_record(&mut project, "wrong").is_err());
        assert_eq!(
            SqliteProjectStore::open_folder(Path::new(&original.path))
                .unwrap()
                .1
                .name,
            original.name
        );
        project.id.clone_from(&original.id);
        rename_record(&mut project, "新名称").unwrap();
        assert_eq!(
            project,
            RecentProjectRef {
                name: "新名称".into(),
                ..original
            }
        );
        assert_eq!(
            SqliteProjectStore::open_folder(Path::new(&project.path))
                .unwrap()
                .1
                .name,
            project.name
        );
        fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn delete_and_retry_undo_restore_favorite_and_order_without_overwriting() {
        let (parent, project) = fixture();
        let path = Path::new(&project.path);
        let other = RecentProjectRef {
            path: "another".into(),
            ..project.clone()
        };
        let mut records = vec![other.clone(), project.clone()];
        let mut home = HomeProjects {
            expanded: Some(project.path.clone()),
            ..Default::default()
        };
        fs::write(path.join("extra.txt"), "keep").unwrap();
        home.delete(&mut records, &project).unwrap();
        assert!(home.expanded.is_none());
        assert!(location(&project.path).is_err());
        assert_eq!(records, std::slice::from_ref(&other));
        fs::create_dir(path).unwrap();
        assert!(home.undo(&mut records).is_err());
        assert_eq!(records, std::slice::from_ref(&other));
        assert_eq!(home.deleted.len(), 1);
        fs::remove_dir(path).unwrap();
        home.undo(&mut records).unwrap();
        assert!(home.deleted.is_empty());
        assert_eq!(fs::read_to_string(path.join("extra.txt")).unwrap(), "keep");
        assert_eq!(records, [other, project]);
        fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn stale_identity_and_missing_path_leave_history_untouched() {
        let (parent, mut project) = fixture();
        let mut home = HomeProjects::default();
        project.id = ProjectId::new().to_string();
        let mut records = vec![project.clone()];
        assert!(home.delete(&mut records, &project).is_err());
        assert!(location(&project.path).is_ok());
        fs::remove_dir_all(parent).unwrap();
        assert!(home.delete(&mut records, &project).is_err());
        assert!(rename_record(&mut project, "wrong").is_err());
        assert_eq!(records, [project]);
        assert!(home.deleted.is_empty());
    }
}

use crate::{app_state::AppState, ui_error::UiError};
use gpui_kit::{App, Entity, Window};
use pg_error::AppResult;
use pg_model::{Document, DocumentId, ProjectId};
use pg_storage::{AutosaveStore, PendingSnapshot};
use std::time::{Duration, Instant};

struct Batch {
    store: AutosaveStore,
    project: ProjectId,
    docs: Vec<Document>,
}
type Stamp = u64;
type Prepared = Vec<(DocumentId, Stamp, AppResult<PendingSnapshot>)>;

fn stamp(doc: &Document) -> Stamp {
    doc.state_version()
}
impl Batch {
    fn prepare(self) -> Prepared {
        self.docs
            .into_iter()
            .map(|doc| (doc.id, stamp(&doc), self.store.prepare(self.project, &doc)))
            .collect()
    }
}
impl AppState {
    pub(crate) fn tab_document(&self, i: usize) -> &Document {
        if self.active_tab == i {
            &self.engine
        } else {
            &self.tabs[i].document
        }
    }
    fn recovery_batch(&self) -> Option<Batch> {
        let project = self.project_id?;
        let docs = self
            .dirty_tabs()
            .into_iter()
            .map(|i| self.tab_document(i))
            .filter(|doc| self.catalog.files.contains_key(&doc.id))
            .filter(|doc| self.catalog.last_autosave.get(&doc.id) != Some(&stamp(doc)))
            .cloned()
            .collect::<Vec<_>>();
        (!docs.is_empty()).then_some(Batch {
            docs,
            project,
            store: self.recovery_store()?,
        })
    }
    fn publish_batch(&mut self, prepared: Prepared) -> AppResult<()> {
        let mut failure = None;
        for (id, old, stage) in prepared {
            let Some(i) = self.tab_for(id) else { continue };
            if !self.catalog.files.contains_key(&id)
                || !self.tab_dirty(i)
                || stamp(self.tab_document(i)) != old
            {
                continue;
            }
            match stage.and_then(|temp| temp.publish()) {
                Ok(_) => {
                    self.catalog.last_autosave.insert(id, old);
                }
                Err(error) => {
                    let error = error.with_field("canvas", id.to_string());
                    if failure.is_none() {
                        failure = Some(error);
                    } else {
                        log::warn!(target: "graphite", "additional autosave failure");
                    }
                }
            }
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

pub fn start_autosave(window: &Window, cx: &App, state: Entity<crate::workspace::Workspace>) {
    let weak = state.downgrade();
    window
        .spawn(cx, async move |cx| {
            let mut last = Instant::now();
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let Ok(batch) = weak.update(cx, |w, cx| {
                    let s = w.state.read(cx);
                    if s.show_welcome
                        || s.project_id.is_none()
                        || s.autosave_seconds == 0
                        || last.elapsed() < Duration::from_secs(s.autosave_seconds)
                    {
                        return None;
                    }
                    w.sync_all_panes(cx);
                    w.state.update(cx, |s, ctx| {
                        last = Instant::now();
                        if let Err(e) = s.persist_workspace() {
                            s.edit_error = Some(UiError::from(e));
                            ctx.notify();
                        }
                        s.recovery_batch()
                    })
                }) else {
                    break;
                };
                let Some(batch) = batch else { continue };
                let project = batch.project;
                let root = batch.store.root().to_owned();
                let prepared = cx
                    .background_executor()
                    .spawn(async move { batch.prepare() })
                    .await;
                if weak
                    .update(cx, |w, cx| {
                        w.sync_all_panes(cx);
                        w.state.update(cx, |s, ctx| {
                            if !s.show_welcome
                                && s.project_id == Some(project)
                                && s.recovery_store().is_some_and(|store| store.root() == root)
                                && let Err(e) = s.publish_batch(prepared)
                            {
                                s.edit_error = Some(UiError::from(e));
                                ctx.notify();
                            }
                        })
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
}

#[cfg(test)]
mod tests {
    use crate::app_state::tests::test_state;
    use pg_model::Point2D;
    #[test]
    fn delayed_autosave_cannot_resurrect_a_saved_or_closed_canvas() {
        let mut s = test_state();
        s.create_project("snapshot-race").unwrap();
        s.create_default_shape_at(Point2D::ORIGIN);
        let staged = s.recovery_batch().unwrap().prepare();
        s.try_save_tab(0).unwrap();
        s.publish_batch(staged).unwrap();
        assert!(
            s.recovery_store()
                .unwrap()
                .list_recovery()
                .unwrap()
                .is_empty()
        );
        s.create_default_shape_at(Point2D::ORIGIN);
        let staged = s.recovery_batch().unwrap().prepare();
        s.resolve_tabs(&[0], false).unwrap();
        s.close_tab(0);
        s.publish_batch(staged).unwrap();
        assert!(
            s.recovery_store()
                .unwrap()
                .list_recovery()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn standalone_never_enters_project_recovery() {
        let mut s = test_state();
        s.create_project("separate").unwrap();
        let project = s.engine.document().id;
        let file = std::env::temp_dir().join(format!("{project}.graphite"));
        s.save_file_as(project, &file).unwrap();
        s.create_default_shape_at(Point2D::ORIGIN);
        assert!(s.recovery_batch().is_none());
        s.switch_tab(0);
        s.create_default_shape_at(Point2D::ORIGIN);
        let batch = s.recovery_batch().unwrap();
        assert_eq!(batch.docs.len(), 1);
        assert_eq!(batch.docs[0].id, project);
    }
}

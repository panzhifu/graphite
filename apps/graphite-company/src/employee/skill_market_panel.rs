//! Human-facing skill market panel: market search, source management and
//! installed skill actions.

use std::path::Path;

use crate::company_workbench::{
    skill_bundle,
    skill_market::{self, MarketSearchResult, SkillSource},
    skill_store,
};
use gpui_kit::{
    AppContext as _, Context, EventEmitter, FocusHandle, ScrollHandle, Window,
    component::input::{InputEvent, InputState},
};

pub(super) enum SkillMarketPanelEvent {
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MarketTab {
    Market,
    Installed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Selection {
    Market {
        source_id: String,
        skill_id: String,
        path: String,
    },
    Installed(String),
}

#[derive(Clone, Debug)]
struct InstalledSkill {
    skill_id: String,
    title: String,
    description: String,
    version: String,
    enabled: bool,
    global: bool,
    always_load: bool,
    source_kind: String,
    source_uri: String,
    checksum: String,
    locally_modified: bool,
    resource_count: usize,
}

struct MarketData {
    sources: Vec<SkillSource>,
    result: MarketSearchResult,
    installed: Vec<InstalledSkill>,
}

pub(super) struct SkillMarketPanel {
    data: Option<Result<MarketData, String>>,
    loading: bool,
    submitting: bool,
    tab: MarketTab,
    selected: Option<Selection>,
    message: Option<(bool, String)>,
    query: gpui_kit::Entity<InputState>,
    source_id: gpui_kit::Entity<InputState>,
    source_target: gpui_kit::Entity<InputState>,
    focus: FocusHandle,
    list_scroll: ScrollHandle,
    detail_scroll: ScrollHandle,
}

impl EventEmitter<SkillMarketPanelEvent> for SkillMarketPanel {}

fn load_data(query: &str) -> Result<MarketData, String> {
    let root = pg_config::FileConfigStore::default_directory();
    if let Err(error) = skill_store::ensure_profile_skills(&root) {
        log::warn!(target: "company.skill", "repair profile skill documents failed: {error}");
    }
    let sources = skill_market::read_sources(&root)?;
    let result = skill_market::search_market(
        &root,
        (!query.trim().is_empty()).then_some(query.trim()),
        None,
    )?;
    let installed = skill_store::list_skills(&root)
        .map_err(|error| error.to_string())?
        .into_iter()
        .filter_map(|document| {
            let skill = document.skill?;
            Some(InstalledSkill {
                skill_id: skill.skill_id,
                title: document.title,
                description: skill.description,
                version: skill.version,
                enabled: skill.enabled,
                global: skill.global,
                always_load: skill.always_load,
                source_kind: skill.source_kind,
                source_uri: skill.source_uri,
                checksum: skill.checksum,
                locally_modified: skill.locally_modified,
                resource_count: skill.resource_count,
            })
        })
        .collect();
    Ok(MarketData {
        sources,
        result,
        installed,
    })
}

fn source_label(source: &SkillSource) -> String {
    match source {
        SkillSource::Local { id, path } => format!("本地 · {id} · {path}"),
        SkillSource::GitHub {
            id, repo, branch, ..
        } => format!(
            "GitHub · {id} · {repo}{}",
            if branch.trim().is_empty() {
                String::new()
            } else {
                format!("@{branch}")
            }
        ),
        SkillSource::Registry { id, url } => format!("Registry · {id} · {url}"),
    }
}

impl SkillMarketPanel {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("搜索技能名称或说明"));
        let source_id =
            cx.new(|cx| InputState::new(window, cx).placeholder("source_id（如 my-skills）"));
        let source_target =
            cx.new(|cx| InputState::new(window, cx).placeholder("本地路径 或 GitHub owner/repo"));
        cx.subscribe(&query, |panel, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                panel.reload(cx);
            }
        })
        .detach();
        let mut panel = Self {
            data: None,
            loading: false,
            submitting: false,
            tab: MarketTab::Market,
            selected: None,
            message: None,
            query,
            source_id,
            source_target,
            focus,
            list_scroll: ScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
        };
        panel.reload(cx);
        panel
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        cx.notify();
        let query = self.query.read(cx).value().trim().to_owned();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { load_data(&query) })
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.loading = false;
                if let Ok(data) = &result {
                    let keep = match &panel.selected {
                        Some(Selection::Market {
                            source_id,
                            skill_id,
                            path,
                        }) => data.result.skills.iter().any(|skill| {
                            &skill.source_id == source_id
                                && &skill.skill_id == skill_id
                                && &skill.path == path
                        }),
                        Some(Selection::Installed(skill_id)) => data
                            .installed
                            .iter()
                            .any(|skill| &skill.skill_id == skill_id),
                        None => false,
                    };
                    if !keep {
                        panel.selected = match panel.tab {
                            MarketTab::Market => {
                                data.result.skills.first().map(|skill| Selection::Market {
                                    source_id: skill.source_id.clone(),
                                    skill_id: skill.skill_id.clone(),
                                    path: skill.path.clone(),
                                })
                            }
                            MarketTab::Installed => data
                                .installed
                                .first()
                                .map(|skill| Selection::Installed(skill.skill_id.clone())),
                        };
                    }
                } else {
                    panel.selected = None;
                }
                panel.data = Some(result);
                cx.notify();
            });
        })
        .detach();
    }

    fn execute(
        &mut self,
        cx: &mut Context<Self>,
        action: impl FnOnce(&Path) -> Result<String, String> + Send + 'static,
    ) {
        if self.submitting {
            return;
        }
        self.submitting = true;
        self.message = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let root = pg_config::FileConfigStore::default_directory();
                    action(&root)
                })
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.submitting = false;
                panel.message = Some(match outcome {
                    Ok(message) => (false, message),
                    Err(error) => (true, error),
                });
                panel.reload(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(SkillMarketPanelEvent::Close);
    }

    fn set_message(&mut self, error: bool, message: impl Into<String>, cx: &mut Context<Self>) {
        self.message = Some((error, message.into()));
        cx.notify();
    }
}

mod installed;
mod market;
mod render;

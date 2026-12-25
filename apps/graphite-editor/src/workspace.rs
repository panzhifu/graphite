#[cfg(feature = "agent")]
mod agent;
pub(crate) mod browser;
#[cfg(all(test, target_os = "windows"))]
mod canvas_ui;
mod dialogs;
mod home_projects;
pub(crate) mod operations;
mod panes;
mod settings;
mod settings_about;
#[cfg(feature = "agent")]
mod settings_ai;
mod settings_plugins;
mod shortcuts;
#[cfg(all(feature = "workflow", not(feature = "agent")))]
mod standalone_workflow;
#[cfg(all(test, target_os = "windows"))]
pub(crate) mod ui_test;
mod updates;
use gpui_kit::component::{
    ActiveTheme,
    input::{InputEvent, InputState},
};
use operations::{Action, Dialog, Screen};
use std::path::PathBuf;

use crate::{
    actions,
    app_state::{AppState, CreateKind},
    canvas_view::CanvasPanel,
    panels::{inspector::InspectorPanel, outline::OutlinePanel, resources::ResourcesPanel},
    shell,
};
// The log console is a development aid: in release builds neither the panel
// nor its dock is created.
#[cfg(debug_assertions)]
use crate::panels::console::ConsolePanel;
use gpui_kit::{
    Context, Entity, Focusable, IntoElement, KeyDownEvent, Render, Window,
    component::dock::{DockArea, DockLayout, DockPlacement, DockSkin},
    div,
    prelude::*,
    px,
};
use std::time::Instant;

use pg_shortcuts::{KeyCombo, Keymap};

/// One split pane: its own live document state and canvas view. `Workspace.state`
/// and `Workspace.canvas` always mirror the focused pane, so existing panels and
/// commands keep operating on the pane the user is working in.
struct CanvasPane {
    state: Entity<AppState>,
    canvas: Entity<CanvasPanel>,
}

pub struct Workspace {
    pub(crate) canvas_search: Entity<InputState>,
    #[cfg(feature = "agent")]
    agent: Option<agent::Panel>,
    area: Entity<DockArea>,
    canvas: Entity<CanvasPanel>,
    pub(crate) state: Entity<AppState>,
    panes: Vec<CanvasPane>,
    focused_pane: usize,
    pub(crate) keymap: Keymap,
    pending_chord: Option<(KeyCombo, Instant)>,
    pub(super) form: Option<Dialog>,
    pub(super) fields: [Entity<InputState>; 2],
    pub(super) search: Entity<InputState>,
    #[cfg(feature = "agent")]
    ai_model: Entity<InputState>,
    #[cfg(feature = "agent")]
    ai_base_url: Entity<InputState>,
    #[cfg(feature = "agent")]
    ai_api_key: Entity<InputState>,
    pub(super) screen: Screen,
    pub(super) config: pg_config::AppConfig,
    pub(super) error: Option<crate::ui_error::UiError>,
    pub(super) info: Option<String>,
    pub(super) remember_parent: bool,
    pub(crate) event_feed_expanded: bool,
    pub(super) resizing: bool,
    pub(super) menu: Option<(PathBuf, f32, f32)>,
    pub(super) tab_menu: Option<usize>,
    pub(super) focus: gpui_kit::FocusHandle,
    pub(super) nav_focus: gpui_kit::FocusHandle,
    pub(super) outline: Entity<OutlinePanel>,
    pub(super) inspector: Entity<InspectorPanel>,
    pub(super) resources: Entity<ResourcesPanel>,
    pub(super) section: browser::Section,
    pub(super) update: updates::UpdateState,

    pub(super) exit_allowed: bool,
    pub(crate) home_canvases: crate::home_canvases::HomeCanvases,
    home_projects: home_projects::HomeProjects,
    home_store: pg_storage::SqliteProjectStore,
    window_title: String,
    language: crate::i18n::Language,
}

impl Workspace {
    /// The canvas focus handle, so the window can focus it on open.
    pub fn canvas_focus_handle(&self, cx: &gpui_kit::App) -> gpui_kit::FocusHandle {
        if self.state.read(cx).show_welcome || self.panes.is_empty() {
            self.focus.clone()
        } else {
            self.canvas.read(cx).focus_handle(cx)
        }
    }

    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        keymap: Keymap,
        config: &pg_config::AppConfig,
    ) -> Self {
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.configure_editor(&config.editor);
            state.configure_appearance(config.appearance.font_size);
            state.preferences = config.workspace.clone();
            state.reload_plugins();
            state
        });
        let plugins = state.read(cx).plugins().clone();
        crate::menu::register_with_plugins(cx, &plugins);
        let area = cx.new(|cx| {
            let skin = DockSkin::new(cx);
            let renderer = std::rc::Rc::new(crate::dock_skin::GraphiteDockArea::new(skin));
            DockArea::new("graphite-workspace", Some(1), window, cx).with_renderer(renderer)
        });

        // One independent live state per canvas tab. The dock owns the tab bar
        // and native drag-to-split; each tab is a native panel with its own doc.
        let tabs = state.read(cx).tabs.clone();
        let active = state.read(cx).active_tab;
        let forks: Vec<_> = tabs
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != active)
            .map(|(i, tab)| {
                let mut s = state
                    .read(cx)
                    .fork_for_pane(pg_model::ActorId::from_u128(i as u128 + 1));
                s.engine.replace_document(tab.document.clone());
                s.history = tab.history.clone();
                s.selection = tab.selection.clone();
                s.camera = tab.camera.clone();
                s.document_title = tab.title.clone();
                s.dirty = tab.dirty;
                s.event_cursor = tab.event_cursor;
                s.event_feed = tab.event_feed.clone();
                s.last_event_change_count = tab.last_event_change_count;
                s
            })
            .collect();
        let mut panes = Vec::new();
        let mut forks = forks.into_iter();
        for i in 0..tabs.len() {
            let tab_state = if i == active {
                state.clone()
            } else {
                cx.new(|_| forks.next().expect("fork per inactive tab"))
            };
            let canvas = cx.new(|cx| CanvasPanel::new(tab_state.clone(), window, cx));
            panes.push(CanvasPane {
                state: tab_state,
                canvas,
            });
        }
        let focused_pane = active.min(panes.len().saturating_sub(1));
        let canvas = panes[focused_pane].canvas.clone();
        let state = panes[focused_pane].state.clone();

        let outline = cx.new(|cx| OutlinePanel::new(state.clone(), cx));
        let inspector = cx.new(|cx| InspectorPanel::new(state.clone(), window, cx));
        #[cfg(debug_assertions)]
        let console = cx.new(|cx| ConsolePanel::new(state.clone(), cx));
        let resources = cx.new(|cx| ResourcesPanel::new(state.clone(), cx));

        let mut center = DockLayout::tabs();
        for pane in &panes {
            center = center.panel_view(
                gpui_kit::component::dock::panel_handle(pane.canvas.clone()),
                cx,
            );
        }
        area.update(cx, |area, cx| {
            area.set_center(center, window, cx);
            area.set_dock(
                DockPlacement::Right,
                DockLayout::tabs().panel(inspector.clone()),
                window,
                cx,
            );
            #[cfg(debug_assertions)]
            area.set_dock(
                DockPlacement::Bottom,
                DockLayout::tabs().panel(console),
                window,
                cx,
            );

            area.set_dock_size(DockPlacement::Right, px(280.), window, cx);
            #[cfg(debug_assertions)]
            area.set_dock_size(DockPlacement::Bottom, px(200.), window, cx);

            area.toggle_dock(DockPlacement::Right, window, cx);
            #[cfg(debug_assertions)]
            area.toggle_dock(DockPlacement::Bottom, window, cx);
        });

        let area_weak = area.downgrade();
        cx.subscribe(
            &area,
            move |this, _, event: &gpui_kit::component::dock::DockEvent, cx| {
                if matches!(event, gpui_kit::component::dock::DockEvent::LayoutChanged) {
                    let _ = &area_weak;
                    this.reconcile_panes(cx);
                }
            },
        )
        .detach();

        crate::autosave::start_autosave(window, cx, state.clone());
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        let fields = std::array::from_fn(|_| cx.new(|cx| InputState::new(window, cx)));
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::ui().search_hint));
        cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify())
            .detach();
        for field in &fields {
            cx.subscribe_in(
                field,
                window,
                |this, input, event: &InputEvent, window, cx| {
                    if matches!(this.form, Some(Dialog::Settings)) && *input == this.fields[1] {
                        if matches!(event, InputEvent::Change) {
                            let path = PathBuf::from(input.read(cx).value().as_str());
                            this.set_default_directory(path, cx);
                        }
                        return;
                    }
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.confirm(window, cx);
                    }
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                },
            )
            .detach();
        }
        cx.defer_in(window, |w, window, cx| w.apply_theme(window, cx));
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |this, cx| {
                if this.exit_allowed {
                    return true;
                }
                if this
                    .panes
                    .iter()
                    .all(|pane| pane.state.read(cx).dirty_tabs().is_empty())
                {
                    this.sync_all_panes(cx);
                    if let Err(err) = this.state.read(cx).persist_workspace() {
                        log::warn!("{err}");
                    }
                    return true;
                }
                this.request(Action::Exit, window, cx);
                false
            })
            .unwrap_or(true)
        });
        if let Some(last) = config.recent_projects.first()
            && !config.workspace.show_home
        {
            let path = PathBuf::from(&last.path);
            cx.defer_in(window, move |this, window, cx| {
                this.request(Action::Open(path), window, cx)
            });
        }
        // Track OS light/dark changes for the whole session. Prefer the
        // window's cached appearance, which is reliable on Linux too.
        cx.observe_window_appearance(window, |this, window, cx| {
            this.apply_theme(window, cx);
            cx.notify();
        })
        .detach();

        let update = updates::UpdateState::default();
        let auto_check = config.update.auto_check && !config.update.manifest_url.is_empty();

        let canvas_search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(crate::i18n::ui().home_canvas_search)
        });
        cx.subscribe(&canvas_search, |_, _, _: &InputEvent, cx| cx.notify())
            .detach();
        #[cfg(feature = "agent")]
        let (ai_model, ai_base_url, ai_api_key) = Self::ai_inputs(config, window, cx);

        let workspace = Self {
            home_canvases: Default::default(),
            home_projects: Default::default(),
            canvas_search,
            home_store: state.read(cx).project_store.clone(),
            area,
            canvas: canvas.clone(),
            state: state.clone(),
            panes,
            focused_pane,
            keymap,
            pending_chord: None,
            #[cfg(feature = "agent")]
            agent: None,
            config: config.clone(),
            form: None,
            fields,
            search,
            #[cfg(feature = "agent")]
            ai_model,
            #[cfg(feature = "agent")]
            ai_base_url,
            #[cfg(feature = "agent")]
            ai_api_key,
            screen: Screen::Home,
            error: None,
            info: None,
            remember_parent: true,
            event_feed_expanded: false,
            resizing: false,
            menu: None,
            tab_menu: None,
            focus: cx.focus_handle(),
            nav_focus: cx.focus_handle(),
            outline,
            inspector,
            resources,
            section: browser::Section::Files,
            update,

            exit_allowed: false,
            window_title: String::new(),
            language: crate::i18n::current(),
        };
        if auto_check {
            cx.defer_in(window, |w, _, cx| w.check_updates(cx));
        }
        workspace
    }

    pub(crate) fn toggle_dock(
        &self,
        placement: DockPlacement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if placement == DockPlacement::Left {
            self.state
                .update(cx, |s, _| s.catalog.sidebar = !s.catalog.sidebar);
            cx.notify();
            return;
        }
        let area = self.area.clone();
        area.update(cx, |area, cx| area.toggle_dock(placement, window, cx));
        cx.notify();
    }

    fn set_create_kind(&self, kind: CreateKind, cx: &mut Context<Self>) {
        self.state.update(cx, |state, ctx| {
            state.set_create_kind(kind);
            ctx.notify();
        });
        cx.notify();
    }

    pub(crate) fn toggle_event_feed(&mut self, cx: &mut Context<Self>) {
        self.event_feed_expanded = !self.event_feed_expanded;
        cx.notify();
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Track which pane the user is working in so cached state/canvas and
        // the dock panels always follow the focused canvas.
        if self.panes.len() > 1
            && let Some(index) = self.panes.iter().enumerate().find_map(|(i, pane)| {
                pane.canvas
                    .read(cx)
                    .focus_handle(cx)
                    .contains_focused(window, cx)
                    .then_some(i)
            })
            && index != self.focused_pane
        {
            self.focus_pane(index, cx);
        }
        let state = self.state.clone();
        let area = self.area.clone();
        let this = cx.entity();
        let show_welcome = state.read(cx).show_welcome;
        let title = if show_welcome {
            String::from("Graphite")
        } else {
            let s = state.read(cx);
            let project = s.project.as_ref().map_or("", |p| p.name.as_str());
            format!("{project} · Graphite")
        };
        if self.window_title != title {
            window.set_window_title(&title);
            self.window_title = title;
        }
        if !show_welcome && !state.read(cx).tabs.is_empty() {
            let refreshed = state.update(cx, |s, _| s.refresh_event_feed());
            if refreshed {
                cx.notify();
            }
        }
        let language = crate::i18n::current();
        if language != self.language {
            self.language = language;
            self.search.update(cx, |input, ctx| {
                input.set_placeholder(crate::i18n::ui().search_hint, window, ctx)
            });
        }
        let empty = state.read(cx).tabs.is_empty();
        #[cfg(feature = "agent")]
        self.check_agent_target(cx);
        let right = if show_welcome {
            div().into_any_element()
        } else if empty {
            self.empty_view(cx)
        } else {
            div()
                .relative()
                .size_full()
                .child(div().absolute().inset_0().child(area))
                .when(state.read(cx).preferences.minimap, |d| {
                    d.child(crate::minimap::floating_minimap(&state, window, cx))
                })
                .into_any_element()
        };
        let body = if show_welcome {
            self.home(cx)
        } else {
            self.editor_body(right, cx)
        };
        let modal = self.dialog_view(cx);
        let popup = self.popup(window, cx);
        let notice = self.notice(cx);

        div()
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .bg(cx.theme().background)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape"
                    && this.form.is_none()
                    && this.menu.is_none()
                    && this.tab_menu.is_none()
                {
                    return;
                }
                if event.keystroke.key == "escape" {
                    this.cancel_modal(window, cx);
                    return;
                }
                if window
                    .context_stack()
                    .iter()
                    .any(|context| context.contains("Input"))
                {
                    this.pending_chord = None;
                    return;
                }
                if this.form.is_none() {
                    this.dispatch_shortcut(event, window, cx);
                }
            }))
            .on_mouse_move(cx.listener(|this, e: &gpui_kit::MouseMoveEvent, _, cx| {
                if this.resizing && e.pressed_button == Some(gpui_kit::MouseButton::Left) {
                    this.state.update(cx, |s, _| {
                        s.catalog.width = (e.position.x.as_f32() - 46.).clamp(180., 500.)
                    });
                    cx.notify();
                }
            }))
            .on_mouse_up_out(
                gpui_kit::MouseButton::Left,
                cx.listener(|w, _, _, _| w.resizing = false),
            )
            .on_mouse_up(
                gpui_kit::MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.resizing = false;
                }),
            )
            .on_action(
                cx.listener(|this, _: &actions::ToggleLeftDock, window, cx| {
                    this.toggle_dock(DockPlacement::Left, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &actions::ToggleRightDock, window, cx| {
                    this.toggle_dock(DockPlacement::Right, window, cx);
                }),
            )
            .on_action(cx.listener(
                |this: &mut Self,
                 _: &actions::ToggleBottomDock,
                 window: &mut Window,
                 cx: &mut Context<Self>| {
                    // The console dock only exists in debug builds; in release
                    // this action is inert.
                    #[cfg(debug_assertions)]
                    this.toggle_dock(DockPlacement::Bottom, window, cx);
                    #[cfg(not(debug_assertions))]
                    {
                        let _ = (this, window, cx);
                    }
                },
            ))
            .on_action(cx.listener(|this, _: &actions::ShowInspector, window, cx| {
                if !this.area.read(cx).is_dock_open(DockPlacement::Right) {
                    this.toggle_dock(DockPlacement::Right, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleGrid, _, cx| {
                this.state.update(cx, |state, _| {
                    state.grid_visible = !state.grid_visible;
                });
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::SetToolSelect, _, cx| {
                this.state.update(cx, |state, _| {
                    state.set_tool(pg_interaction::ToolKind::Select);
                });
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::SetToolHand, _, cx| {
                this.state.update(cx, |state, _| {
                    state.set_tool(pg_interaction::ToolKind::Hand);
                });
                cx.notify();
            }))
            .on_action(
                cx.listener(|this, action: &actions::CreateNode, window, cx| {
                    if this.state.read(cx).show_welcome
                        || this.state.read(cx).tabs.is_empty()
                        || this.form.is_some()
                    {
                        return;
                    }
                    let kind = pg_model::KindId::from_u128(action.kind);
                    let p = window.mouse_position();
                    this.state.update(cx, |s, ctx| {
                        let local = s.canvas_point(p.x.as_f32(), p.y.as_f32());
                        let center = if s.viewport.0 > 0. && s.viewport.1 > 0. {
                            let viewport = pg_model::Rect::new(
                                pg_model::Point2D::ORIGIN,
                                pg_model::Size2D::from_f64(
                                    s.viewport.0 as f64,
                                    s.viewport.1 as f64,
                                ),
                            );
                            if viewport.contains(local) {
                                s.screen_to_world(p.x.as_f32(), p.y.as_f32())
                            } else {
                                s.camera.center
                            }
                        } else {
                            s.camera.center
                        };
                        let id = s.create_registered_kind(kind, center);
                        if s.engine.nodes().contains(id) {
                            s.selection.select(id);
                        }
                        ctx.notify();
                    });
                }),
            )
            .on_action(cx.listener(|this, _: &actions::CreateVideo, _, cx| {
                this.set_create_kind(CreateKind::Video, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::CreateAudio, _, cx| {
                this.set_create_kind(CreateKind::Audio, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::NewCanvas, window, cx| {
                if !this.state.read(cx).show_welcome {
                    this.dialog(Dialog::Canvas, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &actions::SaveAll, _, cx| this.save_all(cx)))
            .on_action(cx.listener(|this, _: &actions::SaveCopy, window, cx| {
                if !this.state.read(cx).show_welcome && !this.state.read(cx).tabs.is_empty() {
                    this.dialog(
                        Dialog::Copy(this.state.read(cx).engine.document().id),
                        window,
                        cx,
                    );
                }
            }))
            .on_action(cx.listener(|this, _: &actions::SaveDocument, _, cx| this.save_current(cx)))
            .on_action(cx.listener(|this, _: &actions::FitView, _, cx| {
                this.state.update(cx, |s, sc| {
                    s.fit_to_content();
                    sc.notify();
                });
            }))
            .on_action(cx.listener(|this, _: &actions::NewProject, window, cx| {
                this.dialog(Dialog::Project, window, cx)
            }))
            .on_action(cx.listener(|this, _: &actions::OpenProject, window, cx| {
                this.choose(operations::Pick::Open, window, cx)
            }))
            .child(body)
            .when(!show_welcome, |d| {
                let d = d
                    .child(shell::floating_top_bar(&state, &this, window, cx))
                    .child(shell::floating_status_bar(
                        &state,
                        self.event_feed_expanded,
                        cx,
                    ));
                #[cfg(feature = "agent")]
                let d = d.children(self.agent_view(cx));
                d
            })
            .children(popup)
            .children(modal)
            .children(notice)
    }
}

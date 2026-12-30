mod asset_panel;
mod bubble;
#[cfg(feature = "agent")]
mod chat;
mod document_panel;
mod frames;
mod left_panel;
#[cfg(feature = "agent")]
mod message_worker;
mod navigation;
mod notification_actions;
mod organization;
mod panels;
mod pilot;
mod plugin_panel;
mod profile;
mod project_canvas;
mod project_diff;
mod render;
mod settings;
mod settings_voice;
mod skill_market_panel;
mod speech;
pub(crate) mod store;
mod task_panel;
mod tts;
mod unread;

gpui_kit::actions!(
    employee_chat,
    [
        HistoryPrevious,
        HistoryNext,
        HistoryPreviousDirect,
        HistoryNextDirect,
        ToggleVoiceInput
    ]
);

use crate::{
    canvas_view,
    employee_scene::{Scene, Spot},
};
use asset_panel::AssetPanel;
use document_panel::DocumentPanel;
use gpui_kit::{
    App, AppContext, Context, Entity, FocusHandle, FontWeight, Image, ImageFormat, MouseButton,
    ObjectFit, Pixels, Point, RenderImage, StyledImage, Task, Window,
    assets::IconName,
    canvas,
    component::{ActiveTheme, Icon, input::InputState, v_flex},
    div, img,
    prelude::*,
    px,
};
use pg_employee::directory::Employee;
use plugin_panel::PluginPanel;
use project_canvas::ProjectCanvas;
use project_diff::ProjectDiffPanel;
use skill_market_panel::SkillMarketPanel;
use std::{collections::HashMap, sync::Arc, time::Instant};
use store::EmployeeStore as _;
use task_panel::TaskPanel;

const BAR: f32 = 40.;
const RAIL: f32 = 76.;

pub(crate) fn open(window: &mut Window, cx: &mut App) -> Entity<EmployeeView> {
    open_gallery(window, cx)
}

fn open_gallery(window: &mut Window, cx: &mut App) -> Entity<EmployeeView> {
    window.set_window_title("Graphite · 公司工作台");
    let config_root = pg_config::FileConfigStore::default_directory();
    if let Err(error) = crate::company_workbench::bootstrap::ensure_default_boss(&config_root) {
        log::warn!(target: "employee", "failed to bootstrap default boss level: {error}");
    }
    if let Err(error) =
        crate::company_workbench::plugin_dev::ensure_plugin_development(&config_root)
    {
        log::warn!(target: "employee", "failed to bootstrap plugin development: {error}");
    }
    let view = cx.new(|cx| EmployeeView::new(window, cx));
    view.read(cx).focus.clone().focus(window, cx);
    view
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ResizeTarget {
    Chat,
    Side,
}

#[derive(Clone, Copy)]
pub(super) struct PanelResize {
    pub(super) target: ResizeTarget,
    pub(super) start_x: f32,
    pub(super) start_width: f32,
}

pub(crate) struct EmployeeView {
    panel: Option<Entity<organization::Management>>,
    task_panel: Option<Entity<TaskPanel>>,
    document_panel: Option<Entity<DocumentPanel>>,
    asset_panel: Option<Entity<AssetPanel>>,
    skill_market_panel: Option<Entity<SkillMarketPanel>>,
    plugin_panel: Option<Entity<PluginPanel>>,
    project_canvas: Option<Entity<ProjectCanvas>>,
    project_diff: Option<Entity<ProjectDiffPanel>>,
    refresh_id: u64,
    pilot: Option<pilot::Pilot>,
    focus: FocusHandle,
    logo: Arc<Image>,
    shadow: Arc<RenderImage>,
    employees: Vec<Employee>,
    loading: Option<Task<()>>,
    error: Option<String>,
    scene: Scene,
    viewport: (f32, f32),
    cache: frames::Cache,
    pressed: Option<usize>,
    resize_drag: Option<PanelResize>,
    last_window_width: f32,
    config: pg_config::AppConfig,
    ai_model: Entity<InputState>,
    ai_base_url: Entity<InputState>,
    ai_api_key: Entity<InputState>,
    settings_open: bool,
    settings_error: Option<crate::ui_error::UiError>,
    settings_info: Option<String>,
    permission_levels: Vec<(u32, String, Vec<String>)>,
    permission_audit: Vec<String>,
    sandbox_mode: String,
    #[cfg(feature = "agent")]
    chat: chat::ChatState,
    #[cfg(feature = "agent")]
    context_windows: chat::ContextWindowCache,
    #[cfg(feature = "agent")]
    chat_busy: chat::BusyRegistry,
    #[cfg(feature = "agent")]
    message_worker: message_worker::MessageWorker,
    #[cfg(feature = "agent")]
    mcp: crate::company_workbench::mcp_runtime::McpRuntime,
    unread_messages: HashMap<String, usize>,
    notifications: pg_canvas_ui::notification::GpuiNotificationSink,
    speech: speech::SpeechHub,
    bubbles: HashMap<String, speech::Bubble>,
    tts: tts::TtsController,
    voice_api_key: Option<String>,
    window_active: bool,
    left_tab: left_panel::LeftTab,
    agent_task_panel: Option<Entity<TaskPanel>>,
    voice_inputs: settings_voice::VoiceInputs,
}

impl EmployeeView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        use pg_config::ConfigStore as _;
        let config = pg_config::FileConfigStore::with_default_directory()
            .load()
            .unwrap_or_default();
        let ai_model = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            input.set_value(config.ai.model.clone(), window, cx);
            input
        });
        let ai_base_url = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            input.set_value(config.ai.base_url.clone(), window, cx);
            input
        });
        let ai_api_key = cx.new(|cx| InputState::new(window, cx).masked(true));
        let voice_inputs = settings_voice::VoiceInputs::new(window, cx);
        #[cfg(feature = "agent")]
        let context_windows = chat::ContextWindowCache::default();
        #[cfg(feature = "agent")]
        let chat_busy = chat::BusyRegistry::default();
        #[cfg(feature = "agent")]
        let message_worker =
            message_worker::MessageWorker::new(chat_busy.clone(), context_windows.clone());
        let (speech, speech_rx) = speech::SpeechHub::new();
        let tts = tts::TtsController::new(config.voice.clone(), None);
        let window_active = window.is_window_active();
        let mut view = Self {
            panel: None,
            task_panel: None,
            document_panel: None,
            asset_panel: None,
            skill_market_panel: None,
            plugin_panel: None,
            project_canvas: None,
            project_diff: None,
            refresh_id: 0,
            pilot: Some(pilot::Pilot::default()),
            focus: cx.focus_handle(),
            logo: Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!(concat!(env!("OUT_DIR"), "/graphite-icon-256.png")).to_vec(),
            )),
            shadow: frames::contact_shadow(),
            employees: Vec::new(),
            loading: None,
            error: None,
            scene: Scene::new(0),
            viewport: (0., 0.),
            cache: frames::Cache::default(),
            pressed: None,
            resize_drag: None,
            last_window_width: 0.,
            config,
            ai_model,
            ai_base_url,
            ai_api_key,
            settings_open: false,
            settings_error: None,
            settings_info: None,
            permission_levels: Vec::new(),
            permission_audit: Vec::new(),
            sandbox_mode: pg_shell::SandboxMode::from_env().as_str().to_owned(),
            #[cfg(feature = "agent")]
            chat: chat::ChatState::default(),
            #[cfg(feature = "agent")]
            context_windows,
            #[cfg(feature = "agent")]
            chat_busy,
            #[cfg(feature = "agent")]
            message_worker,
            #[cfg(feature = "agent")]
            mcp: crate::company_workbench::mcp_runtime::McpRuntime::default(),
            unread_messages: HashMap::new(),
            notifications: pg_canvas_ui::notification::GpuiNotificationSink::new(),
            speech,
            bubbles: HashMap::new(),
            tts,
            voice_api_key: None,
            window_active,
            left_tab: left_panel::LeftTab::Chat,
            agent_task_panel: None,
            voice_inputs,
        };
        crate::company_workbench::task_notification::install_sink(Arc::new(
            view.notifications.clone(),
        ));
        view.start_speech_pump(speech_rx, cx);
        let credential_task = cx.read_credentials("graphite://voice/cloud");
        cx.spawn(async move |weak, cx| {
            if let Ok(Some((_, bytes))) = credential_task.await {
                let key = String::from_utf8_lossy(&bytes).into_owned();
                let _ = weak.update(cx, |view, cx| {
                    view.voice_api_key = Some(key.clone());
                    view.tts.update_config(view.config.voice.clone(), Some(key));
                    cx.notify();
                });
            }
        })
        .detach();
        cx.observe_window_activation(window, |view, window, cx| {
            view.window_active = window.is_window_active();
            if !window.is_window_active() {
                view.leave(cx);
            } else {
                view.refresh_people(None, window, cx);
            }
        })
        .detach();
        cx.on_release(|view, cx| {
            view.cache.clear(cx);
            cx.drop_image(view.shadow.clone(), None);
        })
        .detach();
        #[cfg(feature = "agent")]
        {
            view.configure_message_worker(cx);
            let mcp = view.mcp.clone();
            let root = pg_config::FileConfigStore::default_directory();
            let watch_root = root.clone();
            cx.background_executor()
                .spawn(async move {
                    mcp.load_root(&root);
                })
                .detach();
            view.mcp.watch_root(watch_root);
        }
        view.refresh_unread_counts(cx);
        #[cfg(feature = "agent")]
        view.start_unread_poll(window.window_handle(), cx);
        view.load(cx);
        view
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        if self.loading.is_some() {
            return;
        }
        self.loading = Some(cx.spawn(async move |this, cx| {
            let data = cx
                .background_executor()
                .spawn(async move {
                    let company = store::DirectoryStore::open()?;
                    Ok((company.employees()?, company))
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                let data = data.map(|(people, company)| {
                    view.pilot = Some(pilot::Pilot::connect(company, cx));
                    people
                });
                view.loaded(data, cx);
            });
        }));
        cx.notify();
    }

    fn loaded(&mut self, data: Result<Vec<Employee>, String>, cx: &mut Context<Self>) {
        self.cache.clear(cx);
        self.loading = None;
        (self.employees, self.error) = match data {
            Ok(people) if people.is_empty() && self.pilot.is_none() => (
                people,
                Some("暂无在任员工，可在组织管理中登记试用员工。".into()),
            ),
            Ok(people) => (people, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        self.overview(cx);
    }

    #[cfg(feature = "agent")]
    fn refresh_employees_in_place(&mut self, cx: &mut Context<Self>) {
        if self.loading.is_some() {
            return;
        }
        let Some(store) = self.pilot.as_ref().and_then(|pilot| pilot.store.clone()) else {
            return;
        };
        let focused_id = self
            .scene
            .focused()
            .and_then(|index| self.employees.get(index))
            .map(|person| person.id.clone());
        self.loading = Some(cx.spawn(async move |this, cx| {
            let people = cx
                .background_executor()
                .spawn(async move { store.employees() })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.loading = None;
                match people {
                    Err(error) => view.error = Some(error),
                    Ok(people) => {
                        view.error = None;
                        view.employees = people;
                        view.cache.clear(cx);
                        let focused = focused_id.as_ref().and_then(|id| {
                            view.employees.iter().position(|person| &person.id == id)
                        });
                        view.scene = EmployeeView::scene_for(&view.employees);
                        view.scene.resize(view.viewport.0, view.viewport.1);
                        if let Some(index) = focused
                            && let Some(spot) =
                                view.scene.spots().iter().find(|spot| spot.index == index)
                        {
                            view.scene.down(spot.x, spot.y, Some(index));
                            view.scene.up(spot.x, spot.y, Some(index), Instant::now());
                            let person = view.employees.get(index).cloned();
                            if let Some(pilot) = &mut view.pilot {
                                pilot.sync_drawer_person(person.as_ref(), cx);
                            }
                        } else if focused_id.is_some() {
                            if let Some(pilot) = &mut view.pilot {
                                pilot.close();
                            }
                            view.detach_chat(cx);
                        }
                        if let Some(panel) = view.panel.clone() {
                            panel.update(cx, |panel, cx| panel.refresh(cx));
                        }
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn scene_for(employees: &[Employee]) -> Scene {
        let mut scene = Scene::new(employees.len());
        scene.set_positions(
            employees
                .iter()
                .map(|person| {
                    person
                        .position
                        .map(|(x, y)| pg_model::Point2D::from_f64(x, y))
                })
                .collect(),
        );
        scene
    }

    fn overview(&mut self, cx: &mut Context<Self>) {
        self.left_tab = left_panel::LeftTab::Chat;
        self.agent_task_panel = None;
        self.panel = None;
        self.task_panel = None;
        self.document_panel = None;
        self.asset_panel = None;
        self.skill_market_panel = None;
        self.plugin_panel = None;
        self.project_canvas = None;
        self.project_diff = None;
        #[cfg(feature = "agent")]
        self.detach_chat(cx);
        self.refresh_id += 1;
        if let Some(pilot) = &mut self.pilot {
            pilot.close();
        }
        self.scene = Self::scene_for(&self.employees);
        self.scene.resize(self.viewport.0, self.viewport.1);
        self.pressed = None;
        cx.notify();
    }

    fn local(position: Point<Pixels>) -> (f32, f32) {
        (position.x.as_f32() - RAIL, position.y.as_f32() - BAR)
    }

    fn hit(&self, x: f32, y: f32) -> Option<usize> {
        self.scene
            .spots()
            .iter()
            .rev()
            .find(|&&spot| {
                if self.pilot.is_some() && self.employees[spot.index].model.is_none() {
                    (x - spot.x).abs() <= spot.side.clamp(88., 164.) * 0.5
                        && (y - spot.y).abs() <= 29.
                } else if self.model_error(spot.index).is_some() {
                    let (w, h) = notice_dimensions(spot);
                    (x - spot.x).abs() <= w * 0.5 && (y - spot.y).abs() <= h * 0.5
                } else {
                    self.cache
                        .get(spot.index)
                        .is_some_and(|frame| frame.hit(spot, x, y))
                }
            })
            .map(|spot| spot.index)
    }

    fn model_error(&self, index: usize) -> Option<&str> {
        self.employees[index]
            .model_error
            .as_deref()
            .or_else(|| self.cache.errors.get(&index).map(String::as_str))
    }

    fn leave(&mut self, cx: &mut Context<Self>) {
        self.scene.leave();
        self.pressed = None;
        cx.notify();
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.left_tab = left_panel::LeftTab::Chat;
        self.agent_task_panel = None;
        self.panel = None;
        self.task_panel = None;
        self.document_panel = None;
        self.asset_panel = None;
        self.skill_market_panel = None;
        self.plugin_panel = None;
        self.project_canvas = None;
        self.project_diff = None;
        #[cfg(feature = "agent")]
        self.detach_chat(cx);
        self.refresh_id += 1;
        if let Some(pilot) = &mut self.pilot {
            pilot.close();
        }
        self.scene.reset(Instant::now());
        self.pressed = None;
        cx.notify();
    }

    fn zoom_at(&mut self, x: f32, y: f32, factor: f32, cx: &mut Context<Self>) {
        // Keep adjacent employee IDs readable, including at the minimum window width.
        let min_factor = 0.25 / self.scene.camera().scale.to_f32();
        self.scene.wheel(x, y, factor.max(min_factor));
        cx.notify();
    }

    fn stage(&self, cx: &mut Context<Self>) -> gpui_kit::Stateful<gpui_kit::Div> {
        let camera = self.scene.camera().clone();
        let grid_color = cx.theme().border.alpha(0.9);
        div()
            .id("employee-canvas")
            .relative()
            .size_full()
            .overflow_hidden()
            .when(self.pressed.is_some(), |d| {
                d.cursor(gpui_kit::CursorStyle::ClosedHand)
            })
            .when(self.scene.hover().is_some(), |d| d.cursor_pointer())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, event: &gpui_kit::MouseDownEvent, window, cx| {
                    view.focus.focus(window, cx);
                    let (x, y) = Self::local(event.position);
                    let hit = view.hit(x, y);
                    view.pressed = hit;
                    view.scene.down(x, y, hit);
                    cx.notify();
                }),
            )
            .on_mouse_move(
                cx.listener(|view, event: &gpui_kit::MouseMoveEvent, _, cx| {
                    let (x, y) = Self::local(event.position);
                    let previous = view.scene.hover();
                    let hit = view.hit(x, y);
                    view.scene.motion(x, y, hit);
                    if previous != view.scene.hover()
                        || event.pressed_button == Some(MouseButton::Left)
                    {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|view, event: &gpui_kit::MouseUpEvent, window, cx| {
                    let (x, y) = Self::local(event.position);
                    let hit = view.hit(x, y);
                    view.scene.up(x, y, hit, Instant::now());
                    if let Some((index, (px, py))) = view.scene.take_moved()
                        && let Some(person) = view.employees.get_mut(index)
                    {
                        person.position = Some((px, py));
                        let id = person.id.clone();
                        if let Some(store) = view.pilot.as_ref().and_then(|p| p.store.clone()) {
                            cx.spawn(async move |weak, cx| {
                                let result = cx
                                    .background_executor()
                                    .spawn(async move { store.set_employee_position(&id, px, py) })
                                    .await;
                                let _ = weak.update(cx, |view, cx| {
                                    if let Err(error) = result {
                                        view.error = Some(error);
                                    }
                                    cx.notify();
                                });
                            })
                            .detach();
                        }
                    }
                    if let Some(index) = view.scene.focused() {
                        view.panel = None;
                        view.refresh_id += 1;
                        #[cfg(feature = "agent")]
                        view.open_chat(index, window, cx);
                        #[cfg(not(feature = "agent"))]
                        let _ = index;
                    } else {
                        #[cfg(feature = "agent")]
                        view.detach_chat(cx);
                    }
                    if let Some(pilot) = &mut view.pilot {
                        pilot.show(view.scene.focused().map(|i| &view.employees[i]), window, cx);
                    }
                    view.pressed = None;
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, _, _, cx| view.leave(cx)),
            )
            .on_hover(cx.listener(|view, inside: &bool, _, cx| {
                if !inside {
                    view.leave(cx)
                }
            }))
            .on_mouse_exit(cx.listener(|view, _, _, cx| view.leave(cx)))
            .on_scroll(cx.listener(|view, event: &gpui_kit::ScrollEvent, _, cx| {
                let (x, y) = Self::local(event.position);
                if view.scene.scroll_zoom(x, y, event.delta) {
                    cx.notify();
                }
            }))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        canvas_view::paint_grid(bounds, &camera, grid_color, window);
                    },
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
    }

    fn draw_employee(&self, spot: Spot, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let person = &self.employees[spot.index];
        let selected =
            self.scene.hover() == Some(spot.index) || self.scene.focused() == Some(spot.index);
        let mut group = div().absolute().left(px(spot.x)).top(px(spot.y));
        let foot = if self.pilot.is_some() && person.model.is_none() {
            let width = spot.side.clamp(88., 164.);
            group = group.child(
                v_flex()
                    .absolute()
                    .left(px(-width * 0.5))
                    .top(px(-29.))
                    .w(px(width))
                    .h(px(58.))
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .child(
                        Icon::new(IconName::UserRound)
                            .size(px(18.))
                            .text_color(theme.muted_foreground),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme.muted_foreground)
                            .child("暂无形象"),
                    ),
            );
            29.
        } else if let Some(reason) = self.model_error(spot.index) {
            let (w, h) = notice_dimensions(spot);
            group = group.child(
                v_flex()
                    .absolute()
                    .left(px(-w * 0.5))
                    .top(px(-h * 0.5))
                    .w(px(w))
                    .h(px(h))
                    .items_center()
                    .justify_center()
                    .gap(px(6.))
                    .text_center()
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .child(
                        div()
                            .text_color(theme.danger)
                            .line_clamp(3)
                            .child(reason.to_string()),
                    )
                    .child("请核对工号和形象文件后重试"),
            );
            h * 0.5
        } else if let Some(frame) = self.cache.get(spot.index) {
            let foot = spot.side * frame.bottom;
            let width = (frame.right - frame.left) * spot.side * 0.94;
            let height = width * 0.155;
            group = group
                .child(
                    img(self.shadow.clone())
                        .object_fit(ObjectFit::Fill)
                        .absolute()
                        .left(px(-width * 0.5))
                        .top(px(foot - height * 0.57))
                        .w(px(width))
                        .h(px(height)),
                )
                .child(
                    img(frame.image.clone())
                        .absolute()
                        .size(px(spot.side))
                        .left(px(-spot.side * 0.5))
                        .top(px(-spot.side * 0.5)),
                );
            foot
        } else {
            spot.side * 0.44
        };
        let compact = spot.side < 136.;
        let line = (spot.side * 1.35).clamp(56., 140.);
        let label = v_flex()
            .absolute()
            .w(px(line))
            .left(px(-line * 0.5))
            .top(px(foot + 10.))
            .items_center()
            .gap(px(1.))
            .child(
                div()
                    .text_size(px(if compact { 12. } else { 15. }))
                    .whitespace_nowrap()
                    .line_height(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(selected, |d| d.text_color(theme.primary))
                    .child(person.name.clone()),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .whitespace_nowrap()
                    .line_height(px(16.))
                    .text_color(theme.muted_foreground)
                    .child(person.display_number.clone()),
            );
        let unread = self.unread_count(&person.id);
        let mut group = group.child(label);
        if unread > 0 {
            let badge = if unread > 9 {
                "9+".to_owned()
            } else {
                unread.to_string()
            };
            group = group.child(
                div()
                    .absolute()
                    .left(px(spot.side * 0.28))
                    .top(px(-spot.side * 0.40))
                    .min_w(px(18.))
                    .h(px(18.))
                    .px(px(4.))
                    .rounded(px(9.))
                    .bg(theme.danger)
                    .text_color(theme.primary_foreground)
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(badge),
            );
        }
        group
    }
}

fn notice_dimensions(spot: Spot) -> (f32, f32) {
    (spot.side.clamp(184., 284.), 100.)
}

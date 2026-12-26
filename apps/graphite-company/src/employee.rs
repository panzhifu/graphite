#[cfg(feature = "agent")]
mod chat;
mod document_panel;
mod frames;
mod navigation;
mod organization;
mod panels;
mod pilot;
mod profile;
mod settings;
pub(crate) mod store;
mod task_panel;

gpui_kit::actions!(employee_chat, [HistoryPrevious, HistoryNext]);

use crate::{
    canvas_view,
    employee_scene::{Scene, Spot},
};
use document_panel::DocumentPanel;
use gpui_kit::{
    App, AppContext, Context, Entity, FocusHandle, FontWeight, Image, ImageFormat, MouseButton,
    ObjectFit, Pixels, Point, RenderImage, StyledImage, Task, Window,
    assets::IconName,
    canvas,
    component::{ActiveTheme, Icon, h_flex, input::InputState, v_flex},
    div, img,
    prelude::*,
    px,
};
use pg_employee::directory::Employee;
use std::{sync::Arc, time::Instant};
use store::EmployeeStore as _;
use task_panel::TaskPanel;

const BAR: f32 = 40.;
const RAIL: f32 = 76.;

pub(crate) fn open(window: &mut Window, cx: &mut App) -> Entity<EmployeeView> {
    open_gallery(window, cx)
}

fn open_gallery(window: &mut Window, cx: &mut App) -> Entity<EmployeeView> {
    window.set_window_title("Graphite · 公司工作台");
    let view = cx.new(|cx| EmployeeView::new(window, cx));
    view.read(cx).focus.clone().focus(window, cx);
    view
}

pub(crate) struct EmployeeView {
    panel: Option<Entity<organization::Management>>,
    task_panel: Option<Entity<TaskPanel>>,
    document_panel: Option<Entity<DocumentPanel>>,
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
    config: pg_config::AppConfig,
    ai_model: Entity<InputState>,
    ai_base_url: Entity<InputState>,
    ai_api_key: Entity<InputState>,
    settings_open: bool,
    settings_error: Option<crate::ui_error::UiError>,
    settings_info: Option<String>,
    permission_levels: Vec<(u32, String, Vec<String>)>,
    permission_audit: Vec<String>,
    #[cfg(feature = "agent")]
    chat: chat::ChatState,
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
        let mut view = Self {
            panel: None,
            task_panel: None,
            document_panel: None,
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
            config,
            ai_model,
            ai_base_url,
            ai_api_key,
            settings_open: false,
            settings_error: None,
            settings_info: None,
            permission_levels: Vec::new(),
            permission_audit: Vec::new(),
            #[cfg(feature = "agent")]
            chat: chat::ChatState::default(),
        };
        cx.observe_window_activation(window, |view, window, cx| {
            if !window.is_window_active() {
                view.leave(cx);
            }
        })
        .detach();
        cx.on_release(|view, cx| {
            view.cache.clear(cx);
            cx.drop_image(view.shadow.clone(), None);
        })
        .detach();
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
                        } else if focused_id.is_some() {
                            if let Some(pilot) = &mut view.pilot {
                                pilot.close();
                            }
                            view.close_chat(cx);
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
        self.panel = None;
        self.task_panel = None;
        self.document_panel = None;
        #[cfg(feature = "agent")]
        self.close_chat(cx);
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
        self.panel = None;
        self.task_panel = None;
        self.document_panel = None;
        #[cfg(feature = "agent")]
        self.close_chat(cx);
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
                    } else {
                        #[cfg(feature = "agent")]
                        view.close_chat(cx);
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
                    .child(person.id.clone()),
            );
        group.child(label)
    }
}

fn notice_dimensions(spot: Spot) -> (f32, f32) {
    (spot.side.clamp(184., 284.), 100.)
}

impl Render for EmployeeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let size = window.viewport_size();
        let window_w = size.width.as_f32();
        let narrow = window_w < 1100.;
        let side_panel_open =
            self.panel.is_some() || self.task_panel.is_some() || self.document_panel.is_some();
        let drawer = if side_panel_open {
            None
        } else {
            self.pilot.as_ref().and_then(pilot::Pilot::drawer)
        };
        let width = if side_panel_open {
            (window_w * 0.38).clamp(
                if narrow { 300. } else { 420. },
                if narrow { 420. } else { 520. },
            )
        } else if drawer.is_some() {
            (window_w * 0.32).clamp(if narrow { 280. } else { 320. }, 420.)
        } else {
            0.
        };
        #[cfg(feature = "agent")]
        let chat_active = self.chat.active();
        #[cfg(not(feature = "agent"))]
        let chat_active = false;
        let chat_width = if chat_active {
            (window_w * 0.29).clamp(240., 340.)
        } else {
            0.
        };
        let w = (window_w - RAIL - width - chat_width).max(1.);
        let h = (size.height.as_f32() - BAR).max(1.);
        if self.viewport != (w, h) {
            self.viewport = (w, h);
            self.scene.resize(w, h);
            self.pressed = None;
        }
        if self.scene.tick(Instant::now()) {
            window.request_animation_frame();
        }
        let spots: Vec<_> = self
            .scene
            .spots()
            .into_iter()
            .filter(|p| {
                let r = p.side * 0.5;
                p.x + r >= 0. && p.x - r <= w && p.y + r + 50. >= 0. && p.y - r <= h
            })
            .collect();
        self.prepare(&spots, window.scale_factor(), cx);
        let mut stage = self
            .stage(cx)
            .children(spots.iter().map(|&spot| self.draw_employee(spot, cx)));
        if self.pilot.is_none()
            && let Some(index) = self.scene.hover()
            && let Some(spot) = spots.iter().find(|s| s.index == index)
        {
            stage = stage.child(self.profile(*spot, &spots, cx));
        }
        let mut content = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .child(stage);
        let issue = self.error.is_some()
            || !self.cache.errors.is_empty()
            || self.employees.iter().any(|p| p.model_error.is_some());
        if self.employees.is_empty() {
            let notice = self.error.as_deref().unwrap_or(if self.loading.is_some() {
                "正在读取员工总览…"
            } else {
                "暂无在任员工，可在组织管理中登记试用员工。"
            });
            content = content.child(
                v_flex()
                    .absolute()
                    .inset_0()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(
                        div()
                            .max_w(px(540.))
                            .text_center()
                            .text_sm()
                            .child(notice.to_owned()),
                    )
                    .when(issue, |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child("请检查公司总览目录的读写权限。"),
                        )
                    }),
            );
        } else {
            content = content.child(self.zoom_controls(cx));
        }
        if !side_panel_open && self.pilot.as_ref().and_then(|p| p.store.as_ref()).is_some() {
            content = content.child(self.panel_buttons(cx));
        }
        #[cfg(feature = "agent")]
        if let Some(composer) = self.chat_composer(cx) {
            let composer_width = 520_f32.min((w - 16.).max(180.));
            content = content.child(
                div()
                    .absolute()
                    .left(px(((w - composer_width) * 0.5).max(8.)))
                    .bottom(px(18.))
                    .w(px(composer_width))
                    .child(composer),
            );
        }
        if issue && (self.pilot.is_none() || self.error.is_some()) {
            let hover = cx.theme().muted;
            content = content.child(
                div()
                    .id("reload-roster")
                    .absolute()
                    .bottom(px(18.))
                    .left(px(20.))
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(cx.theme().background)
                    .border_1()
                    .border_color(cx.theme().border)
                    .text_sm()
                    .cursor_pointer()
                    .hover(move |d| d.bg(hover))
                    .child(if self.loading.is_some() {
                        "读取中…"
                    } else {
                        "重新读取"
                    })
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.focus.focus(window, cx);
                        view.load(cx)
                    })),
            );
        }
        #[cfg(feature = "agent")]
        let chat_panel = chat_active.then(|| self.chat_panel(cx)).flatten();
        #[cfg(not(feature = "agent"))]
        let chat_panel: Option<gpui_kit::AnyElement> = None;
        let settings_overlay = self.settings_open.then(|| self.settings_view(cx));
        let root = v_flex()
            .relative()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .track_focus(&self.focus)
            .on_key_down(
                cx.listener(|view, event: &gpui_kit::KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        if view.settings_open {
                            view.close_settings(cx);
                            cx.stop_propagation();
                            return;
                        }
                        if view.pilot.is_some() {
                            view.focus.focus(window, cx);
                        }
                        if view.panel.is_some()
                            || view.task_panel.is_some()
                            || view.document_panel.is_some()
                        {
                            view.close_side_panels(None, window, cx);
                            cx.stop_propagation();
                            return;
                        }
                        view.reset(cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .child(self.title_bar(cx))
            .child(
                h_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .child(self.navigation(cx))
                    .when_some(chat_panel, |row, panel| {
                        row.child(
                            div()
                                .h_full()
                                .w(px(chat_width))
                                .flex_shrink_0()
                                .py(px(10.))
                                .pl(px(10.))
                                .child(panel),
                        )
                    })
                    .child(content)
                    .when_some(self.panel.as_ref(), |row, panel| {
                        row.child(
                            div()
                                .h_full()
                                .w(px(width))
                                .flex_shrink_0()
                                .py(px(10.))
                                .pr(px(10.))
                                .child(panel.clone()),
                        )
                    })
                    .when_some(self.task_panel.as_ref(), |row, panel| {
                        row.child(
                            div()
                                .h_full()
                                .w(px(width))
                                .flex_shrink_0()
                                .py(px(10.))
                                .pr(px(10.))
                                .child(panel.clone()),
                        )
                    })
                    .when_some(self.document_panel.as_ref(), |row, panel| {
                        row.child(
                            div()
                                .h_full()
                                .w(px(width))
                                .flex_shrink_0()
                                .py(px(10.))
                                .pr(px(10.))
                                .child(panel.clone()),
                        )
                    })
                    .when_some(drawer, |row, drawer| {
                        row.child(
                            div()
                                .h_full()
                                .w(px(width))
                                .flex_shrink_0()
                                .py(px(10.))
                                .pr(px(10.))
                                .child(drawer),
                        )
                    }),
            );
        if let Some(overlay) = settings_overlay {
            root.child(overlay)
        } else {
            root
        }
    }
}

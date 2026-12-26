mod frames;
mod organization;
mod panels;
mod pilot;
mod profile;
mod settings;
pub(crate) mod store;

use crate::{
    canvas_view,
    employee_scene::{Scene, Spot},
    shell,
};
use gpui_kit::{
    App, AppContext, Context, Entity, FocusHandle, FontWeight, Image, ImageFormat, MouseButton,
    ObjectFit, Pixels, Point, RenderImage, StyledImage, Task, Window, WindowControlArea,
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
                    if view.scene.focused().is_some() {
                        view.panel = None;
                        view.refresh_id += 1;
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

    fn title_bar(&self, cx: &App) -> impl IntoElement {
        h_flex()
            .h(px(BAR))
            .flex_shrink_0()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .flex_1()
                    .h_full()
                    .pl(px(18.))
                    .gap(px(9.))
                    .window_control_area(WindowControlArea::Drag)
                    .child(img(self.logo.clone()).size(px(22.)))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(15.))
                            .child("Graphite"),
                    )
                    .when(self.pilot.is_some(), |bar| {
                        bar.child(
                            h_flex()
                                .ml(px(4.))
                                .gap_2()
                                .text_size(px(12.))
                                .text_color(cx.theme().muted_foreground)
                                .child(
                                    div()
                                        .text_color(cx.theme().foreground)
                                        .font_weight(FontWeight::MEDIUM)
                                        .rounded(px(6.))
                                        .px_2()
                                        .py_1()
                                        .bg(cx.theme().info.alpha(0.14))
                                        .child("公司工作台"),
                                )
                                .child("本机管理 · 未启用身份验证"),
                        )
                    }),
            )
            .child(shell::window_controls(cx))
    }

    fn navigation(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .w(px(RAIL))
            .flex_shrink_0()
            .h_full()
            .items_center()
            .pt(px(16.))
            .bg(theme.muted.alpha(0.32))
            .border_r_1()
            .border_color(theme.border)
            .child(
                v_flex()
                    .id("employees")
                    .size(px(56.))
                    .rounded(px(12.))
                    .items_center()
                    .justify_center()
                    .gap(px(3.))
                    .bg(theme.primary.alpha(0.11))
                    .text_color(theme.primary)
                    .child(Icon::new(IconName::UsersRound).size(px(20.)))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("员工"),
                    )
                    .cursor_pointer()
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.focus.focus(window, cx);
                        view.overview(cx);
                    })),
            )
            .child(div().flex_1())
            .child(
                v_flex()
                    .id("settings")
                    .size(px(56.))
                    .rounded(px(12.))
                    .items_center()
                    .justify_center()
                    .gap(px(3.))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.muted))
                    .child(Icon::new(IconName::Settings).size(px(20.)))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("设置"),
                    )
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.focus.focus(window, cx);
                        view.open_settings(window, cx);
                    })),
            )
            .pb(px(14.))
    }

    fn zoom_controls(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let hover = theme.muted;
        let icon = |id: &'static str, glyph: IconName, factor: f32| {
            div()
                .id(id)
                .size(px(30.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |d| d.bg(hover))
                .child(Icon::new(glyph).size(px(16.)))
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.focus.focus(window, cx);
                    if factor == 1. {
                        view.reset(cx);
                    } else {
                        let (w, h) = view.viewport;
                        view.zoom_at(w * 0.5, h * 0.5, factor, cx);
                    }
                }))
        };
        h_flex()
            .id("zoom-controls")
            .absolute()
            .bottom(px(18.))
            .right(px(20.))
            .occlude()
            .rounded(px(10.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .shadow_sm()
            .p(px(3.))
            .child(icon("zoom-out", IconName::Minus, 1. / 1.2))
            .child(
                div()
                    .w(px(50.))
                    .text_center()
                    .text_size(px(12.))
                    .child(format!("{:.0}%", self.scene.camera().scale.to_f64() * 100.)),
            )
            .child(icon("zoom-in", IconName::Plus, 1.2))
            .when(self.scene.focused().is_some(), |row| {
                row.child(div().h(px(14.)).w(px(1.)).mx(px(3.)).bg(theme.border))
                    .child(icon("overview", IconName::Scan, 1.))
            })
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
        let drawer = self.pilot.as_ref().and_then(pilot::Pilot::drawer);
        let width = if self.panel.is_some() {
            (size.width.as_f32() * 0.39).clamp(420., 520.)
        } else if drawer.is_some() {
            (size.width.as_f32() * 0.36).clamp(366., 456.)
        } else {
            0.
        };
        let w = (size.width.as_f32() - RAIL - width).max(1.);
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
        if self.panel.is_none() && self.pilot.as_ref().and_then(|p| p.store.as_ref()).is_some() {
            content = content.child(self.panel_buttons(cx));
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
                        if view.panel.is_some() {
                            view.close_panel(None, window, cx);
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
                    .child(content)
                    .when_some(self.panel.as_ref(), |row, panel| {
                        row.child(
                            div()
                                .h_full()
                                .w(px(width))
                                .flex_shrink_0()
                                .child(panel.clone()),
                        )
                    })
                    .when_some(drawer, |row, drawer| {
                        row.child(div().h_full().w(px(width)).flex_shrink_0().child(drawer))
                    }),
            );
        if let Some(overlay) = settings_overlay {
            root.child(overlay)
        } else {
            root
        }
    }
}

use super::*;
use gpui_kit::{
    AnyWindowHandle, HeadlessAppContext, Keystroke, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PlatformInput, ScrollDelta, ScrollEvent, base::Root, component::ThemeMode, platform, point,
    size,
};
use std::{path::PathBuf, time::Duration};

mod company;
mod v2;

struct Gallery {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
    view: Entity<EmployeeView>,
    export: Option<PathBuf>,
}

impl Gallery {
    fn new(w: f32, h: f32, mode: ThemeMode) -> Self {
        Self::build(w, h, mode, false)
    }

    fn build(w: f32, h: f32, mode: ThemeMode, pilot: bool) -> Self {
        let variable = if pilot {
            "GRAPHITE_COMPANY_PREVIEW"
        } else {
            "GRAPHITE_EMPLOYEE_PREVIEW"
        };
        let export = std::env::var_os(variable).map(PathBuf::from);
        let render = export.is_some();
        let mut cx = HeadlessAppContext::with_platform(
            platform::current_text_system(),
            Arc::new(gpui_kit::assets::AllAssets),
            move || {
                if render {
                    platform::current_headless_renderer()
                } else {
                    Ok(None)
                }
            },
        );
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::register_presets(cx);
            crate::theme::apply_theme("Default", mode, cx);
        });
        let mut entity = None;
        let window = cx
            .open_window(size(px(w), px(h)), |window, cx| {
                let view = if pilot {
                    open_pilot(window, cx)
                } else {
                    open(window, cx)
                };
                entity = Some(view.clone());
                cx.new(|cx| Root::new(view, window, cx))
            })
            .unwrap();
        let mut gallery = Self {
            cx,
            window: window.into(),
            view: entity.unwrap(),
            export,
        };
        gallery.draw();
        gallery
    }

    fn draw(&mut self) {
        for _ in 0..3 {
            self.cx.run_until_parked();
            self.cx
                .update_window(self.window, |_, window, cx| window.draw(cx).clear(cx))
                .unwrap();
        }
    }

    fn finish_animation(&mut self) {
        self.cx.update(|cx| {
            self.view.update(cx, |v, cx| {
                v.scene.tick(Instant::now() + Duration::from_secs(1));
                cx.notify();
            })
        });
        self.draw();
    }

    fn inspect<T>(&mut self, f: impl FnOnce(&EmployeeView) -> T) -> T {
        self.cx.update(|cx| f(self.view.read(cx)))
    }

    fn shoot(&mut self, name: &str) {
        if let Some(dir) = &self.export {
            std::fs::create_dir_all(dir).unwrap();
            let image = self.cx.capture_screenshot(self.window).unwrap();
            let path = dir.join(format!("{name}.png"));
            image.save(&path).unwrap();
            eprintln!("{} × {} {}", image.width(), image.height(), path.display());
        }
    }

    fn send(&mut self, event: PlatformInput) {
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.dispatch_event(event, cx);
            })
            .unwrap();
        self.draw();
    }

    fn motion(&mut self, position: Point<Pixels>, drag: bool) {
        self.send(PlatformInput::MouseMove(MouseMoveEvent {
            position,
            pressed_button: drag.then_some(MouseButton::Left),
            ..Default::default()
        }));
    }

    fn down(&mut self, position: Point<Pixels>) {
        self.send(PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            click_count: 1,
            position,
            ..Default::default()
        }));
    }

    fn up(&mut self, position: Point<Pixels>) {
        self.send(PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            click_count: 1,
            position,
            ..Default::default()
        }));
    }

    fn center(&mut self, index: usize) -> Point<Pixels> {
        self.inspect(|v| {
            let spot = v
                .scene
                .spots()
                .into_iter()
                .find(|s| s.index == index)
                .unwrap();
            assert_eq!(
                v.hit(spot.x, spot.y),
                Some(index),
                "{:?}",
                v.model_error(index)
            );
            point(px(spot.x + RAIL), px(spot.y + BAR))
        })
    }
}

#[test]
#[ignore = "requires a Graphite Home with the three commissioned avatars"]
fn headless_gallery() {
    let mut ui = Gallery::new(1280., 800., ThemeMode::Light);
    ui.inspect(|v| {
        assert_eq!(v.error, None);
        assert_eq!(v.employees.len(), 3);
        assert!(
            v.employees.iter().all(|p| p.model.is_some()),
            "missing avatars"
        );
        assert_eq!(v.scene.hover(), None);
        assert_eq!(v.scene.focused(), None);
        let spots = v.scene.spots();
        assert!(
            spots
                .iter()
                .all(|s| s.side > 200. && s.x > 100. && s.y > 100.)
        );
        assert!((spots[0].x - spots[1].x).abs() > 250.);
    });
    ui.shoot("idle");
    let employee = ui.center(1);
    ui.motion(employee, false);
    assert_eq!(ui.inspect(|v| v.scene.hover()), Some(1));
    ui.shoot("hover");
    ui.down(employee);
    assert_eq!(ui.inspect(|v| v.scene.hover()), None);
    ui.up(employee);
    assert_eq!(ui.inspect(|v| v.scene.focused()), Some(1));
    ui.finish_animation();
    let enlarged = ui.center(1);
    ui.motion(enlarged, false);
    assert_eq!(ui.inspect(|v| v.scene.hover()), None);
    ui.shoot("focused");
    let blank = point(px(RAIL + 10.), px(BAR + 10.));
    ui.motion(blank, false);
    ui.motion(enlarged, false);
    assert_eq!(ui.inspect(|v| v.scene.hover()), Some(1));
    ui.shoot("rehover");
    ui.down(enlarged);
    let rotated = enlarged + point(px(80.), px(0.));
    ui.motion(rotated, true);
    ui.up(rotated);
    assert!(ui.inspect(|v| v.scene.yaw(1).abs() > 0.5));
    assert_eq!(ui.inspect(|v| v.scene.hover()), None);
    ui.shoot("rotated");
    ui.cx
        .update_window(ui.window, |_, window, cx| {
            window.dispatch_keystroke(Keystroke::parse("escape").unwrap(), cx);
        })
        .unwrap();
    ui.finish_animation();
    assert_eq!(ui.inspect(|v| v.scene.focused()), None);

    let employee = ui.center(0);
    ui.motion(employee, false);
    ui.down(employee);
    ui.up(employee);
    ui.finish_animation();
    assert_eq!(ui.inspect(|v| v.scene.focused()), Some(0));
    let focused_scale = ui.inspect(|v| v.scene.camera().scale);
    let focused_plus = point(px(1204.), px(763.));
    ui.motion(focused_plus, false);
    ui.down(focused_plus);
    ui.up(focused_plus);
    let zoomed = ui.inspect(|v| v.scene.camera().scale);
    assert!(zoomed > focused_scale);
    let enlarged = ui.center(0);
    ui.motion(enlarged, false);
    ui.down(enlarged);
    ui.up(enlarged);
    ui.finish_animation();
    assert_eq!(ui.inspect(|v| v.scene.camera().scale), zoomed);
    assert_eq!(ui.inspect(|v| v.scene.hover()), None);
    ui.down(blank);
    ui.up(blank);
    ui.finish_animation();
    assert_eq!(ui.inspect(|v| v.scene.focused()), None);
    let corner = ui.inspect(|v| {
        let s = v.scene.spots()[0];
        let (x, y) = (s.x - 0.49 * s.side, s.y - 0.49 * s.side);
        assert!(v.hit(x, y).is_none());
        point(px(x + RAIL), px(y + BAR))
    });
    let camera = ui.inspect(|v| v.scene.camera().clone());
    ui.down(corner);
    let panned = corner + point(px(62.), px(40.));
    ui.motion(panned, true);
    ui.up(panned);
    assert_ne!(ui.inspect(|v| v.scene.camera().center), camera.center);
    ui.send(PlatformInput::Scroll(ScrollEvent {
        position: panned,
        delta: ScrollDelta::Lines(point(0., 3.)),
        ..Default::default()
    }));
    assert!(ui.inspect(|v| v.scene.camera().scale) > camera.scale);
    let zoom_in = point(px(1240.), px(763.));
    let zoomed = ui.inspect(|v| v.scene.camera().scale);
    ui.motion(zoom_in, false);
    ui.down(zoom_in);
    ui.up(zoom_in);
    assert!(ui.inspect(|v| v.scene.camera().scale) > zoomed);
    let far_edge = point(px(1250.), px(52.));
    for _ in 0..2 {
        ui.motion(blank, false);
        ui.down(blank);
        ui.motion(far_edge, true);
        ui.up(far_edge);
    }
    ui.inspect(|v| {
        assert!(v.scene.focused().is_none());
        assert!(
            v.scene
                .spots()
                .iter()
                .all(|s| s.x - s.side * 0.5 > v.viewport.0)
        );
    });
    let navigation = point(px(RAIL * 0.5), px(BAR + 42.));
    ui.motion(navigation, false);
    ui.down(navigation);
    ui.up(navigation);
    assert_eq!(
        ui.inspect(|v| v.scene.camera().clone()),
        pg_model::Camera::default()
    );
    assert_eq!(ui.inspect(|v| v.scene.yaw(1)), 0.);
    ui.inspect(|v| {
        for s in v.scene.spots() {
            assert!(s.x > s.side * 0.5 && s.x + s.side * 0.5 < v.viewport.0);
            assert!(v.cache.get(s.index).is_some());
        }
    });
    ui.shoot("restored");
    for _ in 0..3 {
        ui.send(PlatformInput::Scroll(ScrollEvent {
            position: blank,
            delta: ScrollDelta::Lines(point(0., -30.)),
            ..Default::default()
        }));
    }
    assert!((ui.inspect(|v| v.scene.camera().scale.to_f32()) - 0.25).abs() < 1e-5);

    let missing = roster::load_from(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("missing-roster")
            .as_path(),
    );
    assert!(missing.is_err());
    ui.cx
        .update(|cx| ui.view.update(cx, |v, cx| v.loaded(missing, cx)));
    ui.draw();
    assert!(ui.inspect(|v| v.employees.is_empty() && v.error.is_some()));
    ui.shoot("missing");
    let reload = point(px(127.), px(763.));
    ui.motion(reload, false);
    ui.down(reload);
    ui.up(reload);
    assert!(ui.inspect(|v| v.employees.len() == 3 && v.error.is_none()));
    ui.center(1);
    drop(ui);
    let mut compact = Gallery::new(860., 540., ThemeMode::Dark);
    compact.shoot("compact-dark");
    let center = compact.center(0);
    compact.motion(center, false);
    assert_eq!(compact.inspect(|v| v.scene.hover()), Some(0));
    compact.shoot("compact-hover");
    compact.down(center);
    compact.up(center);
    compact.finish_animation();
    compact.motion(blank, false);
    let enlarged = compact.center(0);
    compact.motion(enlarged, false);
    assert_eq!(compact.inspect(|v| v.scene.hover()), Some(0));
    compact.shoot("compact-rehover");
}

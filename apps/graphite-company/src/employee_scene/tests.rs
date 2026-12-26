use super::*;

fn gallery(count: usize, w: f32, h: f32) -> Scene {
    let mut scene = Scene::new(count);
    scene.resize(w, h);
    scene
}

fn spot(scene: &Scene, index: usize) -> Spot {
    scene
        .spots()
        .into_iter()
        .find(|s| s.index == index)
        .unwrap()
}

fn click(scene: &mut Scene, index: usize, now: Instant) {
    let s = spot(scene, index);
    scene.down(s.x, s.y, Some(index));
    scene.up(s.x, s.y, Some(index), now);
}

fn finish(scene: &mut Scene, start: Instant) {
    assert!(!scene.tick(start + Duration::from_secs(1)));
    assert!(!scene.moving());
}

fn close(a: f32, b: f32) {
    assert!((a - b).abs() < 0.005, "{a} != {b}");
}

#[test]
fn overview_is_a_balanced_shallow_triangle() {
    let scene = gallery(3, 1090., 750.);
    assert_eq!(scene.camera(), &Camera::default());
    let [left, mid, right] = [0, 1, 2].map(|i| spot(&scene, i));
    assert!(left.x < mid.x && mid.x < right.x);
    close(mid.x, 545.);
    close(left.x + right.x, 1090.);
    assert!(mid.y < right.y && right.y < left.y);
    assert!((left.y - mid.y) < left.side);
    assert!((left.y + mid.y + right.y) / 3. < 375.);
    for s in scene.spots() {
        assert!((240.0..=285.0).contains(&s.side));
        close(s.side, mid.side);
    }
}

#[test]
fn all_models_and_labels_fit_in_paint_order() {
    for (w, h) in [
        (1090., 750.),
        (320., 200.),
        (220., 400.),
        (640., 360.),
        (1600., 310.),
    ] {
        for count in 0..=9 {
            let scene = gallery(count, w, h);
            let spots = scene.spots();
            assert_eq!(spots.len(), count);
            for (i, a) in spots.iter().enumerate() {
                let r = a.side / 2.;
                assert!(
                    r > 0. && a.x >= r && a.x + r <= w && a.y >= r && a.y + r + 50. <= h,
                    "{w}x{h} {count} {a:?}"
                );
                for b in &spots[i + 1..] {
                    assert!(a.y <= b.y);
                    assert!(
                        (b.x - a.x).abs() >= a.side || b.y - a.y >= a.side + 50.,
                        "{w}x{h} {count} {a:?} {b:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn focus_isolates_one_model_without_culling() {
    let now = Instant::now();
    for (w, h) in [
        (1090., 750.),
        (320., 200.),
        (220., 400.),
        (640., 360.),
        (1600., 310.),
        (460., 340.),
    ] {
        for index in 0..3 {
            let mut scene = gallery(3, w, h);
            let before = spot(&scene, index);
            click(&mut scene, index, now);
            assert_eq!(scene.focused(), Some(index));
            finish(&mut scene, now);
            assert_eq!(scene.spots().len(), 3);
            for s in scene.spots() {
                let r = s.side / 2.;
                if s.index == index {
                    close(s.x, w / 2.);
                    close(s.y, (h - 50.) / 2.);
                    assert!(
                        s.side > before.side
                            && s.x >= r
                            && s.y >= r
                            && s.x + r <= w
                            && s.y + r + 50. <= h
                    );
                } else {
                    assert!(
                        s.x + r < 0. || s.x - r > w || s.y + r < 0. || s.y - r > h,
                        "{w}x{h} {index} {s:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn refocus_preserves_zoom_after_plus() {
    let mut scene = gallery(3, 1204., 760.);
    let now = Instant::now();
    click(&mut scene, 1, now);
    finish(&mut scene, now);
    close(scene.camera().scale.to_f32(), 2.4);
    scene.wheel(602., 380., 1.2);
    let zoomed = scene.camera().scale;
    close(zoomed.to_f32(), 2.88);

    click(&mut scene, 1, now);
    finish(&mut scene, now);
    assert_eq!(scene.camera().scale, zoomed);
    close(spot(&scene, 1).y, 355.);
    assert_eq!(scene.hover(), None);
    scene.reset(now);
    finish(&mut scene, now);
    assert_eq!(scene.camera(), &Camera::default());
}

#[test]
fn focus_preserves_zoom_from_overview_and_restores_it_on_blank_click() {
    let mut scene = gallery(3, 1204., 760.);
    let now = Instant::now();
    let left = spot(&scene, 0);
    scene.wheel(left.x, left.y, 3.);
    let overview = scene.camera().clone();

    click(&mut scene, 0, now);
    finish(&mut scene, now);
    assert_eq!(scene.camera().scale, overview.scale);
    let focused = spot(&scene, 0);
    close(focused.x, 602.);
    close(focused.y, 355.);
    assert_eq!(scene.hover(), None);
    scene.down(5., 5., None);
    scene.up(5., 5., None, now);
    finish(&mut scene, now);
    assert_eq!(scene.camera(), &overview);
}

#[test]
fn pan_and_zoom_preserve_screen_delta_and_world_anchor() {
    let mut scene = gallery(3, 1090., 750.);
    let now = Instant::now();
    let at = Point2D::from_f64(141., 227.);
    let viewport = Size2D::from_f64(1090., 750.);
    let world = scene.camera().screen_to_world(at, viewport);
    scene.motion(141., 227., Some(0));
    scene.wheel(141., 227., 1.75);
    assert_eq!(scene.hover(), None);
    scene.motion(141., 227., Some(0));
    assert_eq!(scene.hover(), None);
    close(scene.camera().scale.to_f32(), 1.75);
    let after = scene.camera().world_to_screen(world, viewport);
    close(after.x.to_f32(), 141.);
    close(after.y.to_f32(), 227.);
    let before = spot(&scene, 1);
    scene.down(10., 20., None);
    scene.motion(11., 21., None);
    close(spot(&scene, 1).x, before.x);
    scene.motion(73., 80., Some(0));
    assert_eq!(scene.hover(), None);
    scene.up(81., 95., Some(0), now);
    let after = spot(&scene, 1);
    close(after.x, before.x + 71.);
    close(after.y, before.y + 75.);
    scene.motion(81., 95., Some(0));
    assert_eq!(scene.hover(), None);
    assert_eq!(scene.focused(), None);
    assert_eq!(scene.yaw(0), 0.);
}

#[test]
fn overview_drag_moves_position_and_focused_drag_rotates() {
    let mut scene = gallery(3, 1090., 750.);
    let now = Instant::now();
    let before = spot(&scene, 0);
    scene.motion(before.x, before.y, Some(0));
    assert_eq!(scene.hover(), Some(0));
    scene.down(before.x, before.y, Some(0));
    assert_eq!(scene.hover(), None);
    scene.motion(before.x + 70., before.y + 40., Some(0));
    let after = spot(&scene, 0);
    close(after.x, before.x + 70.);
    close(after.y, before.y + 40.);
    assert_eq!(scene.yaw(0), 0.);
    assert_eq!(scene.focused(), None);
    let moved = scene.take_moved().unwrap();
    assert_eq!(moved.0, 0);
    let viewport = Size2D::from_f64(1090., 750.);
    let before_world = scene.camera().screen_to_world(
        Point2D::from_f64(before.x.into(), before.y.into()),
        viewport,
    );
    close(moved.1.0 as f32, before_world.x.to_f32() + 70.);
    scene.up(before.x + 70., before.y + 40., Some(0), now);
    assert_eq!(scene.focused(), None);
    assert_eq!(scene.yaw(0), 0.);

    let position_spot = spot(&scene, 0);
    click(&mut scene, 0, now);
    finish(&mut scene, now);
    let focused_before = spot(&scene, 0);
    scene.motion(focused_before.x, focused_before.y, Some(0));
    scene.down(focused_before.x, focused_before.y, Some(0));
    scene.motion(focused_before.x + 60., focused_before.y, Some(0));
    assert!(scene.yaw(0) > 0.);
    assert!(scene.take_moved().is_none());
    scene.up(focused_before.x + 60., focused_before.y, Some(0), now);
    finish(&mut scene, now);
    let focused_after = spot(&scene, 0);
    close(focused_after.x, focused_before.x);
    assert_eq!(scene.focused(), Some(0));
    let _ = position_spot;
}

#[test]
fn focus_requires_real_exit_then_reentry_even_after_redraw() {
    let mut scene = gallery(3, 1090., 750.);
    let now = Instant::now();
    let s = spot(&scene, 1);
    scene.motion(s.x, s.y, Some(1));
    assert_eq!(scene.hover(), Some(1));
    scene.down(s.x, s.y, Some(1));
    scene.up(s.x + 1., s.y + 1., Some(1), now);
    assert_eq!(scene.yaw(1), 0.);
    assert_eq!(scene.focused(), Some(1));
    assert_eq!(scene.hover(), None);
    assert!(scene.moving());
    assert!(scene.tick(now + Duration::from_millis(100)));
    scene.motion(12., 16., None);
    scene.motion(545., 350., Some(1));
    assert_eq!(scene.hover(), None);
    finish(&mut scene, now);
    for _ in 0..3 {
        scene.resize(1090., 750.);
        scene.motion(545., 350., None);
        scene.motion(545., 350., Some(1));
    }
    scene.motion(550., 350., Some(1));
    assert_eq!(scene.hover(), None);
    scene.motion(560., 350., Some(1));
    assert_eq!(scene.hover(), None);
    scene.motion(20., 20., None);
    scene.motion(540., 350., Some(1));
    assert_eq!(scene.hover(), Some(1));
    click(&mut scene, 1, now);
    assert_eq!(scene.hover(), None);
    scene.motion(530., 350., Some(1));
    assert_eq!(scene.hover(), None);
    scene.leave();
    scene.motion(530., 350., Some(1));
    assert_eq!(scene.hover(), Some(1));
}

#[test]
fn reset_and_blank_click_restore_the_same_original_view_even_after_switching() {
    for esc in [false, true] {
        let mut scene = gallery(3, 1090., 750.);
        let start = Instant::now();
        scene.down(10., 20., None);
        scene.up(85., 95., None, start);
        scene.wheel(220., 200., 1.15);
        let before = scene.camera().clone();
        click(&mut scene, 0, start);
        let switch = start + Duration::from_millis(50);
        assert!(scene.tick(switch));
        let current = scene.camera().clone();
        click(&mut scene, 1, switch);
        assert_eq!(scene.camera(), &current);
        assert_eq!(scene.focused(), Some(1));
        finish(&mut scene, switch);
        let return_start = switch + Duration::from_secs(2);
        scene.motion(10., 20., None);
        scene.motion(545., 350., Some(1));
        assert_eq!(scene.hover(), Some(1));
        if esc {
            scene.reset(return_start);
        } else {
            scene.down(5., 5., None);
            scene.up(5., 5., None, return_start);
        }
        assert_eq!(scene.hover(), None);
        assert_eq!(scene.focused(), None);
        assert!(scene.tick(return_start + Duration::from_millis(90)));
        assert_ne!(scene.camera(), &before);
        scene.motion(545., 350., Some(0));
        finish(&mut scene, return_start);
        scene.motion(545., 350., Some(1));
        assert_eq!(scene.hover(), None);
        assert_eq!(scene.camera(), &before);
    }
}

#[test]
fn centered_zoom_is_monotone_and_reset_can_be_interrupted() {
    let mut scene = gallery(3, 1090., 750.);
    let now = Instant::now();
    let original = scene.camera().clone();
    let mut last = spot(&scene, 0);
    click(&mut scene, 0, now);
    assert!(scene.tick(now));
    assert_eq!(scene.camera(), &original);
    for ms in (10..=500).step_by(10) {
        let moving = scene.tick(now + Duration::from_millis(ms));
        let current = spot(&scene, 0);
        assert!(current.x >= last.x - 0.001 && current.x <= 545.001);
        assert!(current.y <= last.y + 0.001 && current.y >= 349.999);
        assert!(current.side >= last.side);
        assert_eq!(moving, scene.moving());
        last = current;
        if !moving {
            break;
        }
    }
    close(last.x, 545.);
    close(last.side, 630.);
    let reset = now + Duration::from_secs(1);
    scene.reset(reset);
    let switch = reset + Duration::from_millis(250);
    assert!(scene.tick(switch));
    click(&mut scene, 1, switch);
    finish(&mut scene, switch);
    assert_eq!(scene.focused(), Some(1));
    let end = switch + Duration::from_secs(2);
    scene.reset(end);
    finish(&mut scene, end);
    assert_eq!(scene.camera(), &original);
}

#[test]
fn wheel_interrupts_travel_and_cancels_pending_click_without_losing_return_view() {
    let mut scene = gallery(3, 1090., 750.);
    let start = Instant::now();
    click(&mut scene, 1, start);
    assert!(scene.tick(start + Duration::from_millis(100)));
    let mid = scene.camera().clone();
    scene.down(535., 340., Some(1));
    scene.wheel(535., 340., 1.2);
    assert!(!scene.moving());
    assert!(scene.camera().scale > mid.scale);
    scene.motion(536., 340., Some(1));
    assert_eq!(scene.hover(), None);
    scene.up(536., 340., Some(1), start);
    assert!(!scene.moving());
    scene.motion(542., 340., Some(1));
    assert_eq!(scene.hover(), None);
    scene.down(4., 5., None);
    scene.up(44., 55., None, start);
    assert_eq!(scene.focused(), Some(1));
    scene.reset(start);
    finish(&mut scene, start);
    assert_eq!(scene.camera(), &Camera::default());
}

#[test]
fn resize_reframes_during_and_after_travel_without_creating_a_hover() {
    let mut scene = gallery(3, 1090., 750.);
    let now = Instant::now();
    click(&mut scene, 2, now);
    scene.resize(280., 180.);
    assert!(scene.tick(now + Duration::from_millis(100)));
    finish(&mut scene, now);
    let s = spot(&scene, 2);
    close(s.x, 140.);
    close(s.y, 65.);
    scene.resize(800., 640.);
    let s = spot(&scene, 2);
    close(s.x, 400.);
    close(s.y, 295.);
    close(s.side, 531.);
    scene.motion(s.x, s.y, Some(2));
    assert_eq!(scene.hover(), None);
    scene.resize(0., 0.);
    close(spot(&scene, 2).x, 400.);
    scene.reset(now);
    finish(&mut scene, now);
    assert_eq!(scene.camera(), &Camera::default());
}

#[test]
fn missing_or_changed_hits_and_cancelled_presses_do_not_focus() {
    let mut scene = gallery(3, 1090., 750.);
    let now = Instant::now();
    scene.motion(180., 410., Some(0));
    assert_eq!(scene.hover(), Some(0));
    scene.motion(545., 240., Some(1));
    assert_eq!(scene.hover(), Some(1));
    scene.motion(5., 5., None);
    assert_eq!(scene.hover(), None);
    scene.down(180., 410., Some(0));
    scene.up(180., 410., Some(1), now);
    scene.down(180., 410., Some(0));
    scene.leave();
    scene.up(180., 410., Some(0), now);
    scene.down(180., 410., Some(0));
    scene.reset(now);
    scene.up(180., 410., Some(0), now);
    scene.down(180., 410., Some(100));
    scene.up(180., 410., Some(100), now);
    assert_eq!(scene.focused(), None);
    assert!(!scene.moving());
    let mut empty = gallery(0, 0., 0.);
    empty.motion(100., 100., Some(0));
    empty.down(100., 100., Some(0));
    empty.up(100., 100., Some(0), now);
    assert!(empty.spots().is_empty());
    assert_eq!(empty.hover(), None);
    assert_eq!(empty.focused(), None);
}

#[test]
fn invalid_pointer_samples_cannot_corrupt_rotation_or_trigger_a_click() {
    let mut scene = gallery(3, 1090., 750.);
    let now = Instant::now();
    scene.down(180., 410., Some(0));
    scene.motion(f32::NAN, 410., Some(0));
    scene.up(180., 410., Some(0), now);
    assert_eq!(scene.yaw(0), 0.);
    assert_eq!(scene.focused(), None);
    scene.wheel(12., f32::INFINITY, 2.);
    for factor in [0., -1., f32::NAN, f32::INFINITY] {
        scene.wheel(15., 10., factor);
    }
    assert_eq!(scene.camera(), &Camera::default());
}

#[test]
fn narrow_overviews_keep_three_label_columns_or_stagger_the_rows() {
    for (w, h) in [
        (668., 490.),
        (400., 320.),
        (320., 200.),
        (220., 400.),
        (240., 800.),
    ] {
        let scene = gallery(3, w, h);
        let spots = scene.spots();
        for (i, s) in spots.iter().enumerate() {
            assert!(s.x >= 70. && s.x + 70. <= w, "{w}x{h} {s:?}");
            for other in &spots[i + 1..] {
                assert!(
                    (other.x - s.x).abs() >= 140. || other.y - s.y >= s.side + 50.,
                    "{w}x{h} {s:?} {other:?}"
                );
            }
        }
    }
}

#[test]
fn gallery_scroll_keeps_pointer_anchor_and_minimum_scale() {
    use gpui_kit::{ScrollDelta, point};
    let mut scene = gallery(3, 1090., 750.);
    let at = Point2D::from_f64(243., 291.);
    let before = scene.camera.screen_to_world(at, scene.layout.viewport);
    assert!(!scene.scroll_zoom(243., 291., ScrollDelta::Lines(point(1., 0.))));
    assert!(scene.scroll_zoom(243., 291., ScrollDelta::Lines(point(0., 3.))));
    close(scene.camera.scale.to_f32(), 1.1);
    for _ in 0..6 {
        scene.scroll_zoom(243., 291., ScrollDelta::Pages(point(0., -1.)));
    }
    close(scene.camera.scale.to_f32(), 0.25);
    let after = scene.camera.screen_to_world(at, scene.layout.viewport);
    close(before.x.to_f32(), after.x.to_f32());
    close(before.y.to_f32(), after.y.to_f32());
}

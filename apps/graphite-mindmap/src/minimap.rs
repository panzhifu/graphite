//! Bottom-right graph overview. Click to centre, or grab and drag the viewport.
use std::rc::Rc;

use crate::app_state::AppState;
use gpui_kit::{
    App, Bounds, Context, CursorStyle, Entity, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, Window, canvas, component::ActiveTheme, div, fill,
    point, prelude::*, px, size,
};
use pg_model::{DocumentId, Fixed, NodeId, Point2D, Rect, Size2D, Vector2D};

const MAP_W: f32 = 180.;
const MAP_H: f32 = 120.;
const DRAG_THRESHOLD: f32 = 3.;

#[derive(Clone, Copy)]
struct Projection {
    screen: Bounds<Pixels>,
    world: Rect,
}

impl Projection {
    fn world_point(self, p: Point<Pixels>) -> Point2D {
        let local = p - self.screen.origin;
        let fraction = |v: Pixels, total: Pixels| {
            (f64::from(v.as_f32()) / f64::from(total.as_f32()).max(1.)).clamp(0., 1.)
        };
        self.world.origin
            + Vector2D::from_f64(
                self.world.size.width.to_f64() * fraction(local.x, self.screen.size.width),
                self.world.size.height.to_f64() * fraction(local.y, self.screen.size.height),
            )
    }

    fn screen_rect(self, r: Rect) -> Bounds<Pixels> {
        let x = f64::from(self.screen.size.width.as_f32()) / self.world.size.width.to_f64();
        let y = f64::from(self.screen.size.height.as_f32()) / self.world.size.height.to_f64();
        let offset = self.world.origin.vector_to(r.origin);
        Bounds::new(
            self.screen.origin
                + point(
                    px((offset.x.to_f64() * x) as f32),
                    px((offset.y.to_f64() * y) as f32),
                ),
            size(
                px((r.size.width.to_f64() * x).max(1.) as f32),
                px((r.size.height.to_f64() * y).max(1.) as f32),
            ),
        )
    }
}

#[derive(Clone, Copy)]
struct Drag {
    start: Point<Pixels>,
    offset: Vector2D,
    moving: bool,
}

impl Drag {
    fn target(&mut self, map: Projection, p: Point<Pixels>, released: bool) -> Option<Point2D> {
        let delta = p - self.start;
        self.moving |= delta.x.as_f32().hypot(delta.y.as_f32()) >= DRAG_THRESHOLD;
        if !self.moving {
            return released.then(|| map.world_point(self.start));
        }
        Some(
            (map.world_point(p) + self.offset)
                .max(map.world.min())
                .min(map.world.max()),
        )
    }
}

struct Overview {
    document: DocumentId,
    map: Projection,
    nodes: Vec<Rect>,
}

impl Overview {
    fn new(state: &AppState, screen: Bounds<Pixels>, view: Rect) -> Self {
        let nodes: Vec<_> = state
            .engine
            .nodes()
            .iter()
            .filter_map(|(key, _)| {
                let id = NodeId::from_u128(*key);
                if !state.engine.is_node_visible(id) {
                    return None;
                }
                state.engine.spatial().bounds_of(id).map(|b| b.rect)
            })
            .collect();
        let content = nodes.iter().copied().fold(view, Rect::union);
        let margin = (content.size.width.to_f64() * 0.05).max(20.);
        let world = content.inflate(Fixed::from_f64(margin));
        Self {
            document: state.engine.document().id,
            map: Projection { screen, world },
            nodes,
        }
    }
}

#[derive(Default)]
struct Navigation {
    overview: Option<Rc<Overview>>,
    drag: Option<Drag>,
}

fn viewport(state: &AppState) -> Rect {
    state.camera.visible_world_rect(Size2D::from_f64(
        state.viewport.0 as f64,
        state.viewport.1 as f64,
    ))
}

impl Navigation {
    fn prepare(&mut self, state: &AppState, bounds: Bounds<Pixels>) -> (Rc<Overview>, Rect) {
        let view = viewport(state);
        // Freeze the projection while panning. Re-fitting to the moving camera
        // would turn a constant mouse speed into an accelerating drag.
        if self.drag.is_some()
            && let Some(frame) = &self.overview
            && frame.document == state.engine.document().id
            && frame.map.screen == bounds
        {
            return (Rc::clone(frame), view);
        }
        self.drag = None;
        let frame = Rc::new(Overview::new(state, bounds, view));
        self.overview = Some(Rc::clone(&frame));
        (frame, view)
    }

    fn press(&mut self, state: &AppState, p: Point<Pixels>) -> Option<Point2D> {
        let frame = self.overview.as_ref()?;
        if frame.document != state.engine.document().id {
            return None;
        }
        let target = frame.map.world_point(p);
        let grab = viewport(state).contains(target);
        self.drag = Some(Drag {
            start: p,
            offset: if grab {
                target.vector_to(state.camera.center)
            } else {
                Vector2D::ZERO
            },
            moving: !grab,
        });
        (!grab).then_some(target)
    }

    fn track(&mut self, document: DocumentId, p: Point<Pixels>, released: bool) -> Option<Point2D> {
        let frame = self.overview.as_ref()?;
        if frame.document != document {
            self.drag = None;
            return None;
        }
        let target = self.drag.as_mut()?.target(frame.map, p, released);
        if released {
            self.drag = None;
        }
        target
    }
}

fn pan(state: &Entity<AppState>, target: Option<Point2D>, cx: &mut App) {
    if let Some(center) = target
        && state.read(cx).camera.center != center
    {
        state.update(cx, |s, cx| {
            s.camera.center = center;
            cx.notify();
        });
    }
}

// Window capture keeps the gesture alive beyond the thumbnail and prevents
// a release over the graph from finishing a canvas gesture.
fn track_pointer(nav: &Entity<Navigation>, state: &Entity<AppState>, window: &mut Window) {
    let motion = nav.clone();
    let moving = state.clone();
    window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
        if !phase.capture() || motion.read(cx).drag.is_none() {
            return;
        }
        if e.pressed_button != Some(MouseButton::Left) {
            motion.update(cx, |nav, _| nav.drag = None);
            window.refresh();
            return;
        }
        let doc = moving.read(cx).engine.document().id;
        let target = motion.update(cx, |nav, _| nav.track(doc, e.position, false));
        pan(&moving, target, cx);
        cx.stop_propagation();
    });
    let release = nav.clone();
    let releasing = state.clone();
    window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
        if !phase.capture() || e.button != MouseButton::Left || release.read(cx).drag.is_none() {
            return;
        }
        let doc = releasing.read(cx).engine.document().id;
        let target = release.update(cx, |nav, _| nav.track(doc, e.position, true));
        pan(&releasing, target, cx);
        window.refresh();
        cx.stop_propagation();
    });
}

pub(super) fn floating_minimap(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut Context<crate::workspace::Workspace>,
) -> impl IntoElement {
    let nav = window.use_state(cx, |window, cx: &mut Context<Navigation>| {
        cx.observe_window_activation(window, |nav, window, _| {
            if !window.is_window_active() {
                nav.drag = None;
            }
        })
        .detach();
        Navigation::default()
    });
    let pressed = state.clone();
    let preparing = state.clone();
    let painting = state.clone();
    let prepare = nav.clone();
    let paint = nav.clone();
    let dragging = nav.read(cx).drag.is_some();
    div()
        .absolute()
        .bottom(px(32.))
        .right_0()
        .m_2()
        .occlude()
        .cursor(if dragging {
            CursorStyle::ClosedHand
        } else {
            CursorStyle::OpenHand
        })
        .child(
            canvas(
                move |bounds, _, cx| {
                    prepare.update(cx, |nav, cx| nav.prepare(preparing.read(cx), bounds))
                },
                move |bounds, (frame, view), window, cx| {
                    track_pointer(&paint, &painting, window);
                    let accent = cx.theme().accent;
                    window.paint_quad(fill(bounds, cx.theme().background.alpha(0.92)));
                    for &r in &frame.nodes {
                        window.paint_quad(fill(
                            frame.map.screen_rect(r),
                            cx.theme().border.alpha(0.8),
                        ));
                    }
                    let outline = fill(
                        frame.map.screen_rect(view),
                        accent.alpha(if paint.read(cx).drag.is_some() {
                            0.18
                        } else {
                            0.08
                        }),
                    )
                    .border_widths(px(2.))
                    .border_color(accent);
                    window.paint_quad(outline);
                },
            )
            .w(px(MAP_W))
            .h(px(MAP_H)),
        )
        .on_mouse_down(
            MouseButton::Left,
            window.listener_for(&nav, move |nav, e: &MouseDownEvent, window, cx| {
                let target = nav.press(pressed.read(cx), e.position);
                pan(&pressed, target, cx);
                window.refresh();
                cx.stop_propagation();
            }),
        )
        .rounded(px(6.))
        .border_1()
        .border_color(cx.theme().border)
        .overflow_hidden()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_state::tests::test_state;

    fn pos(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }
    fn bounds() -> Bounds<Pixels> {
        Bounds::new(pos(421., 73.), size(px(200.), px(130.)))
    }

    #[test]
    fn click_uses_actual_bounds_and_tolerates_small_motion() {
        let state = test_state();
        let mut nav = Navigation::default();
        let (frame, _) = nav.prepare(&state, bounds());
        let p = pos(471., 138.);
        let expected = frame.map.world_point(p);
        assert_eq!(
            expected.x,
            frame.map.world.origin.x + frame.map.world.size.width / Fixed::from_f64(4.)
        );
        assert_eq!(expected.y, state.camera.center.y);
        assert_eq!(nav.press(&state, p), None);
        assert_eq!(
            nav.track(state.engine.document().id, pos(472., 139.), false),
            None
        );
        assert_eq!(
            nav.track(state.engine.document().id, pos(472., 139.), true),
            Some(expected)
        );
        assert!(nav.drag.is_none());
    }

    #[test]
    fn grabbed_view_keeps_offset_and_projection_across_frames() {
        let mut state = test_state();
        let mut nav = Navigation::default();
        let (frame, _) = nav.prepare(&state, bounds());
        let p = pos(481., 125.);
        let start = state.camera.center;
        assert_eq!(nav.press(&state, p), None);
        for dx in [10., 20., 30., 40., 0.] {
            let next = pos(p.x.as_f32() + dx, p.y.as_f32());
            let center = nav.track(state.engine.document().id, next, false).unwrap();
            let delta = frame
                .map
                .world_point(p)
                .vector_to(frame.map.world_point(next));
            assert_eq!(center, start + delta);
            state.camera.center = center;
            let (current, view) = nav.prepare(&state, bounds());
            assert!(Rc::ptr_eq(&frame, &current));
            assert_eq!(view.center(), center);
        }
        assert_eq!(nav.track(state.engine.document().id, p, true), Some(start));
        assert!(
            nav.track(state.engine.document().id, pos(552., 140.), false)
                .is_none()
        );
    }

    #[test]
    fn outside_view_jumps_immediately_then_drags_and_stops_at_boundary() {
        let mut state = test_state();
        state.create_default_shape_at(Point2D::from_f64(4000., 1800.));
        let mut nav = Navigation::default();
        let (frame, _) = nav.prepare(&state, bounds());
        let p = pos(551., 143.);
        state.camera.center = nav.press(&state, p).unwrap();
        assert_eq!(state.camera.center, frame.map.world_point(p));
        let next = pos(576., 165.);
        assert_eq!(
            nav.track(state.engine.document().id, next, false),
            Some(frame.map.world_point(next))
        );
        assert_eq!(
            nav.track(state.engine.document().id, pos(900., 400.), true),
            Some(frame.map.world.max())
        );
        assert!(nav.drag.is_none());
    }

    #[test]
    fn layout_changes_or_another_tab_end_the_gesture() {
        let mut state = test_state();
        let mut nav = Navigation::default();
        nav.prepare(&state, bounds());
        nav.press(&state, pos(521., 138.));
        let resized = Bounds::new(pos(450., 80.), bounds().size);
        nav.prepare(&state, resized);
        assert!(nav.drag.is_none());
        nav.press(&state, pos(550., 145.));
        state.new_tab();
        assert!(
            nav.track(state.engine.document().id, pos(560., 155.), true)
                .is_none()
        );
        assert!(nav.drag.is_none());
    }

    #[test]
    fn fit_and_overview_follow_visibility_and_fold_history() {
        use graphite_notes::SIMPLE_NOTE_KIND;
        use pg_model::{NodeFlags, ResolvedCommand};
        let mut state = test_state();
        state.set_viewport(800., 600.);
        let root = state.create_kind_at(SIMPLE_NOTE_KIND, Point2D::ORIGIN);
        let child = state.create_child_node(root, SIMPLE_NOTE_KIND).unwrap();
        let hidden = state.create_kind_at(SIMPLE_NOTE_KIND, Point2D::from_f64(-4000., 6000.));
        for (id, flag) in [
            (hidden, NodeFlags::HIDDEN),
            (root, crate::mindmap::BRANCH_COLLAPSED),
        ] {
            state.submit_payload(ResolvedCommand::SetNodeFlag {
                id,
                flag: flag.bits(),
                enabled: true,
            });
        }
        for folded in [true, false, true] {
            state.fit_to_content();
            let frame = Overview::new(&state, bounds(), viewport(&state));
            let layout = crate::canvas_view::canvas_layout(&state, |_, _| unreachable!());
            let tree = pg_model::build_render_tree(&layout, state.plugins());
            assert_eq!(frame.nodes.len(), if folded { 1 } else { 2 });
            assert_eq!(tree.visible().count(), frame.nodes.len());
            assert_eq!(layout.visibility().collapsed.contains(&root), folded);
            let at = layout.spatial().bounds_of(child).unwrap().rect.center();
            assert_eq!(
                pg_interaction::tool::hit_test(&layout, at),
                (!folded).then_some(child)
            );
            assert_eq!(
                state.camera.center,
                frame
                    .nodes
                    .iter()
                    .copied()
                    .reduce(Rect::union)
                    .unwrap()
                    .center()
            );
            if folded {
                assert!(state.undo());
            } else {
                assert!(state.redo());
            }
        }
    }
}

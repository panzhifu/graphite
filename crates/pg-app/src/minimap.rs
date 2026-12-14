//! Bottom-right minimap: a thumbnail of the whole graph with the current
//! viewport rectangle. Click to recentre the camera on that world position.

use crate::app_state::AppState;
use gpui_kit::{
    Bounds, Context, Entity, Hsla, IntoElement, MouseButton, MouseDownEvent, Pixels, Window,
    canvas, component::ActiveTheme, div, fill, point, prelude::*, px, size,
};
use pg_model::{NodeId, Rect, Size2D};

const MAP_W: f32 = 180.0;
const MAP_H: f32 = 120.0;

/// Immutable snapshot prepared in prepaint for the minimap paint closure.
struct MinimapSnapshot {
    bounds: Rect,
    nodes: Vec<Rect>,
    view_rect: Rect,
}

/// Render the minimap overlay. Uses `window.use_state` so the snapshot lives
/// per-window without needing its own Entity/focus plumbing.
pub(super) fn floating_minimap(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut Context<crate::workspace::Workspace>,
) -> impl IntoElement {
    let s = state.clone();
    let snapshot_window = window.use_state(cx, |_, _| MinimapSnapshot {
        bounds: Rect::new(pg_model::Point2D::ORIGIN, Size2D::ZERO),
        nodes: Vec::new(),
        view_rect: Rect::new(pg_model::Point2D::ORIGIN, Size2D::ZERO),
    });
    let click_state = state.clone();

    div()
        .absolute()
        .bottom(px(32.0))
        .right_0()
        .m_2()
        .child(
            canvas(
                {
                    let snapshot_window = snapshot_window.clone();
                    let app_state = s.clone();
                    move |_bounds, _window, cx| {
                        let st = app_state.read(cx);
                        let viewport = Size2D::from_f64(st.viewport.0 as f64, st.viewport.1 as f64);
                        let view_rect = st.camera.visible_world_rect(viewport);
                        let mut content = view_rect;
                        for (key, _) in st.document.nodes().iter() {
                            if let Some(wb) =
                                st.document.spatial().bounds_of(NodeId::from_u128(*key))
                            {
                                content = content.union(wb.rect);
                            }
                        }
                        let margin = (content.size.width.to_f64() * 0.05).max(20.0);
                        content = content.inflate(pg_model::Fixed::from_f64(margin));
                        let nodes: Vec<Rect> = st
                            .document
                            .nodes()
                            .iter()
                            .filter_map(|(key, _)| {
                                st.document
                                    .spatial()
                                    .bounds_of(NodeId::from_u128(*key))
                                    .map(|wb| wb.rect)
                            })
                            .collect();
                        snapshot_window.update(cx, |snap, _| {
                            snap.bounds = content;
                            snap.nodes = nodes;
                            snap.view_rect = view_rect;
                        });
                        MinimapSnapshot {
                            bounds: content,
                            nodes: Vec::new(),
                            view_rect,
                        }
                    }
                },
                {
                    let snapshot_window = snapshot_window.clone();
                    move |bounds, _snapshot, window, cx| {
                        let (bounds_snapshot, accent, surface, border) = {
                            let snap = snapshot_window.read(cx);
                            (
                                MinimapSnapshot {
                                    bounds: snap.bounds,
                                    nodes: snap.nodes.clone(),
                                    view_rect: snap.view_rect,
                                },
                                cx.theme().accent,
                                cx.theme().background,
                                cx.theme().border,
                            )
                        };
                        paint_minimap(bounds, &bounds_snapshot, accent, surface, border, window);
                    }
                },
            )
            .w(px(MAP_W))
            .h(px(MAP_H)),
        )
        .on_mouse_down(
            MouseButton::Left,
            window.listener_for(
                &snapshot_window,
                move |_snap, event: &MouseDownEvent, window, cx| {
                    let pos = event.position;
                    let win = window.viewport_size();
                    // Minimap sits at bottom-right with m_2 (8px) margin and above
                    // the 28px status bar: its origin in window coordinates:
                    let origin_x = win.width - px(MAP_W) - px(8.0);
                    let origin_y = win.height - px(MAP_H) - px(8.0) - px(32.0);
                    let local_x = ((pos.x - origin_x).as_f32() / MAP_W).clamp(0.0, 1.0) as f64;
                    let local_y = ((pos.y - origin_y).as_f32() / MAP_H).clamp(0.0, 1.0) as f64;
                    click_state.update(cx, |state, _| {
                        let viewport =
                            Size2D::from_f64(state.viewport.0 as f64, state.viewport.1 as f64);
                        let mut content = state.camera.visible_world_rect(viewport);
                        for (key, _) in state.document.nodes().iter() {
                            if let Some(wb) =
                                state.document.spatial().bounds_of(NodeId::from_u128(*key))
                            {
                                content = content.union(wb.rect);
                            }
                        }
                        let margin = (content.size.width.to_f64() * 0.05).max(20.0);
                        content = content.inflate(pg_model::Fixed::from_f64(margin));
                        state.camera.center = pg_model::Point2D::from_f64(
                            content.origin.x.to_f64() + content.size.width.to_f64() * local_x,
                            content.origin.y.to_f64() + content.size.height.to_f64() * local_y,
                        );
                    });
                    cx.notify();
                },
            ),
        )
        .rounded(px(6.0))
        .border_1()
        .border_color(cx.theme().border)
        .overflow_hidden()
}

fn paint_minimap(
    bounds: Bounds<Pixels>,
    snapshot: &MinimapSnapshot,
    accent: Hsla,
    surface: Hsla,
    border: Hsla,
    window: &mut Window,
) {
    window.paint_quad(fill(bounds, surface.alpha(0.92)));
    let c = snapshot.bounds;
    let cw = c.size.width.to_f64().max(1.0) as f32;
    let ch = c.size.height.to_f64().max(1.0) as f32;
    let to_local = |r: Rect| {
        let x = (r.origin.x.to_f64() - c.origin.x.to_f64()) as f32 / cw * MAP_W;
        let y = (r.origin.y.to_f64() - c.origin.y.to_f64()) as f32 / ch * MAP_H;
        Bounds::new(
            point(bounds.origin.x + px(x), bounds.origin.y + px(y)),
            size(
                px((r.size.width.to_f64() as f32 / cw * MAP_W).max(1.0)),
                px((r.size.height.to_f64() as f32 / ch * MAP_H).max(1.0)),
            ),
        )
    };
    for rect in &snapshot.nodes {
        let b = to_local(*rect);
        window.paint_quad(fill(b, border.alpha(0.8)));
    }
    let view = to_local(snapshot.view_rect);
    let outline = fill(view, Hsla::transparent_black())
        .border_widths(px(2.0))
        .border_color(accent);
    window.paint_quad(outline);
}

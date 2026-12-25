use crate::canvas_view::label;
use crate::{app_state::AppState, canvas_view::CanvasSnapshot};
use gpui_kit::{
    App, Bounds, Hsla, PathBuilder, Pixels, Point, Window, component::ActiveTheme, fill, hsla,
    point, px, size,
};
use pg_interaction::{ToolKind, wires::WireLayout};
use pg_model::{AttrValue, Document, Point2D, PortDirection, ResolvedCommand as Cmd, Size2D};

impl AppState {
    fn touches_placeholder(&self, command: &Cmd) -> bool {
        match command {
            Cmd::RemoveNode { id } => self.protects_placeholder(*id),
            Cmd::AddEdge { source, target, .. } => {
                self.read_only(*source) || self.read_only(*target)
            }
            Cmd::ConnectPorts { connection, .. } | Cmd::ReconnectPorts { connection, .. } => {
                self.read_only(connection.source.node) || self.read_only(connection.target.node)
            }
            _ => false,
        }
    }

    pub fn begin_slice(&mut self, layout: &Document, wires: &WireLayout, at: Point2D) -> bool {
        self.tool.tool() == ToolKind::Select
            && self.create_kind == crate::app_state::CreateKind::None
            && !self.panning
            && !self.tool.is_dragging()
            && self.slider.is_none()
            && self.resize.is_none()
            && self.wiring.begin_slice(layout, wires, at)
    }

    pub fn finish_slice(&mut self, layout: &Document, wires: &WireLayout, at: Point2D) {
        if !self.wiring.slicing() {
            return;
        }
        let commands = self.wiring.release(layout, wires, at);
        if commands.is_empty() || commands.iter().any(|cmd| self.touches_placeholder(cmd)) {
            return;
        }
        self.submit_payloads(commands);
        for id in self.selection.to_vec() {
            if !self.engine.nodes().contains(id) {
                self.selection.remove(id);
            }
        }
    }

    pub fn wire_press(
        &mut self,
        layout: &Document,
        wires: &WireLayout,
        at: Point2D,
        cut: bool,
        shift: bool,
    ) -> bool {
        if self.tool.tool() != ToolKind::Select {
            return false;
        }
        let insert = if shift && self.selection.len() == 1 {
            self.selection.anchor()
        } else {
            None
        };
        let Some(commands) = self.wiring.press(layout, wires, at, cut, insert) else {
            return false;
        };
        self.tool.cancel();
        self.selection.clear();
        self.submit_wires(commands);
        true
    }

    pub fn submit_wires(&mut self, payloads: Vec<Cmd>) {
        if payloads.is_empty() || payloads.iter().any(|cmd| self.touches_placeholder(cmd)) {
            return;
        }
        let select = payloads.first().and_then(|p| match p {
            Cmd::ReconnectPorts { id, .. } => Some(*id),
            _ => None,
        });
        self.submit_payloads(payloads);
        self.wiring.selected = select.filter(|id| self.engine.edges().contains(*id));
    }
}

fn screen(bounds: Bounds<Pixels>, s: &CanvasSnapshot, v: Size2D, p: Point2D) -> Point<Pixels> {
    let q = s.camera.world_to_screen(p, v);
    bounds.origin + point(px(q.x.to_f32()), px(q.y.to_f32()))
}

fn stroke(points: &[Point<Pixels>], color: Hsla, width: f32, arrow: bool, window: &mut Window) {
    if points.len() < 2 {
        return;
    }
    let mut line = PathBuilder::stroke(px(width));
    line.move_to(points[0]);
    for &p in &points[1..] {
        line.line_to(p);
    }
    if let Ok(path) = line.build() {
        window.paint_path(path, color);
    }
    if !arrow {
        return;
    }
    let end = points[points.len() - 1];
    let Some(d) = points
        .iter()
        .rev()
        .map(|&p| end - p)
        .find(|d| d.x.as_f32().hypot(d.y.as_f32()) >= 12.)
    else {
        return;
    };
    let len = d.x.as_f32().hypot(d.y.as_f32());
    let (x, y) = (d.x.as_f32() / len, d.y.as_f32() / len);
    let tip = end - point(px(x * 5.), px(y * 5.));
    let mut head = PathBuilder::fill();
    head.move_to(tip);
    for side in [-4., 4.] {
        head.line_to(tip - point(px(8. * x + side * y), px(8. * y - side * x)));
    }
    head.close();
    if let Ok(path) = head.build() {
        window.paint_path(path, color);
    }
}

pub(super) const BLUE: Hsla = hsla(0.58, 0.86, 0.57, 1.);
pub(super) const RED: Hsla = hsla(0.01, 0.84, 0.60, 1.);
const GREEN: Hsla = hsla(0.43, 0.67, 0.45, 1.);

pub(super) fn paint_edges(
    bounds: Bounds<Pixels>,
    s: &CanvasSnapshot,
    v: Size2D,
    window: &mut Window,
    cx: &mut App,
) {
    let preview = &s.wire_preview;
    let project = |p: &Point2D| screen(bounds, s, v, *p);
    for (&id, path) in &s.wires.paths {
        if preview.replacing == Some(id) {
            continue;
        }
        let selected = s.edge == Some(id);
        let color = if preview.cut.contains(&id) {
            RED
        } else if selected {
            BLUE
        } else {
            cx.theme().muted_foreground
        };
        let points: Vec<_> = path.iter().map(project).collect();
        stroke(
            &points,
            color,
            if selected { 3.5 } else { 2. },
            true,
            window,
        );
        if let Some(text) = s
            .document
            .edges()
            .get(id)
            .and_then(|e| e.attributes.get("label"))
            .and_then(AttrValue::as_str)
        {
            label(
                text,
                if points.len() == 2 {
                    point(
                        (points[0].x + points[1].x) * 0.5,
                        (points[0].y + points[1].y) * 0.5,
                    )
                } else {
                    points[points.len() / 2]
                } - point(px(0.), px(18.)),
                color,
                window,
                cx,
            );
        }
    }
}

pub(super) fn paint_ports(
    bounds: Bounds<Pixels>,
    s: &CanvasSnapshot,
    v: Size2D,
    window: &mut Window,
    cx: &mut App,
) {
    let preview = &s.wire_preview;
    let color = if preview.valid {
        GREEN
    } else if preview.candidate.is_some() || preview.cutting {
        RED
    } else {
        BLUE
    };
    let points: Vec<_> = preview
        .points
        .iter()
        .map(|&p| screen(bounds, s, v, p))
        .collect();
    stroke(&points, color, 2.5, !preview.cutting, window);
    let hover = s.wires.port_at(s.cursor, false);
    for (pin, &pos) in &s.wires.ports {
        let Some(port) = s.document.port(pin) else {
            continue;
        };
        let center = screen(bounds, s, v, pos);
        if !bounds.contains(&center) {
            continue;
        }
        let active = preview.candidate.as_ref() == Some(pin);
        let hovered = hover == Some(pin);
        // Advanced port nodes reveal handles only while wiring or hovering
        // the exact port; content nodes declare no ports and stay clean.
        if !active && !hovered && !s.wiring_active {
            continue;
        }
        let r = if active || hovered { 6. } else { 4. };
        let tint = if active {
            color
        } else if let Some([r, g, b]) = port.color {
            gpui_kit::rgb(u32::from_be_bytes([0, r, g, b])).into()
        } else if port.direction == PortDirection::Input {
            GREEN
        } else {
            BLUE
        };
        let circle = Bounds::new(center - point(px(r), px(r)), size(px(2. * r), px(2. * r)));
        window.paint_quad(
            fill(circle, tint)
                .corner_radii(px(r))
                .border_widths(px(1.))
                .border_color(cx.theme().colors.background),
        );
        if hovered && s.wire_hint.is_none() {
            let ui = crate::i18n::ui();
            let side = ui.side(port.side);
            let direction = ui.port_direction(port.direction);
            label(
                &format!(
                    "{side} · {direction} · {} · {}",
                    ui.port_label(port),
                    port.data_type
                ),
                center + point(px(9.), px(-25.)),
                cx.theme().foreground,
                window,
                cx,
            );
        }
    }
    if let Some(text) = &s.wire_hint {
        label(
            text,
            bounds.origin + point(px(14.), px(12.)),
            RED,
            window,
            cx,
        );
    }
}

use pg_model::{Camera, Fixed, Point2D, Size2D, Vector2D};
use std::time::{Duration, Instant};

const DRAG_THRESHOLD: f32 = 3.;
const TRAVEL_TIME: Duration = Duration::from_millis(340);

#[derive(Debug, Clone, Copy)]
pub(crate) struct Spot {
    pub index: usize,
    pub x: f32,
    pub y: f32,
    pub side: f32,
}

struct Layout {
    viewport: Size2D,
    centers: Vec<Point2D>,
    side: f64,
    label: f64,
}

impl Layout {
    fn new(count: usize, viewport: Size2D) -> Self {
        let width = viewport.width.to_f64();
        let height = viewport.height.to_f64();
        let max_rows = (height / 60.).floor().max(1.) as usize;
        let label_columns = ((width / 140.) as usize).clamp(1, 3);
        let columns = count.clamp(1, label_columns).max(count.div_ceil(max_rows));
        let rows = count.div_ceil(columns).max(1);
        let pitch = width / columns as f64;
        let row_height = height / rows as f64;
        let label = 50_f64.min(row_height * 0.85);
        // Leave enough space to push both neighbours offscreen at full focus.
        let side = if columns < 3 && rows > 1 {
            (width * 0.24).min((row_height - label) * 0.68)
        } else {
            (pitch * 0.71).min((row_height - label) * 0.375)
        };
        let centers = (0..count)
            .map(|index| {
                let row = index / columns;
                let col = index % columns;
                let occupied = columns.min(count - row * columns);
                let stagger = match occupied {
                    3.. => [0.22, -0.46, 0.10][col % 3],
                    2 => [-0.22, 0.14][col],
                    _ => 0.,
                };
                let x = if columns == 1 && rows > 1 {
                    [-0.42, 0.42, -0.25][row % 3] * (width - 140.).max(0.)
                } else {
                    (col as f64 - (occupied - 1) as f64 * 0.5) * pitch
                };
                let y = (row as f64 - (rows - 1) as f64 * 0.5) * row_height;
                Point2D::from_f64(x, y + stagger * side - label * 0.5)
            })
            .collect();
        Self {
            viewport,
            centers,
            side,
            label,
        }
    }

    fn close_up(&self, center: Point2D, min_scale: Fixed) -> Camera {
        let target = self
            .viewport
            .width
            .to_f64()
            .min(self.viewport.height.to_f64() - self.label)
            * 0.90;
        let mut camera = Camera::default();
        camera.set_scale(Fixed::from_f64(target / self.side).max(min_scale));
        camera.center = center;
        camera.center.y = camera.center.y + Fixed::from_f64(self.label * 0.5) / camera.scale;
        camera
    }
}

struct Focus {
    index: usize,
    previous: Camera,
}

struct Travel {
    from: Camera,
    to: Camera,
    start: Instant,
}

enum Profile {
    Hidden,
    Visible(usize),
    AwaitExit(usize),
}

impl Profile {
    fn hide(&mut self) {
        if matches!(self, Self::Visible(_)) {
            *self = Self::Hidden;
        }
    }
}

struct Press {
    hit: Option<usize>,
    last: (f32, f32),
    dragging: bool,
}

pub(crate) struct Scene {
    camera: Camera,
    layout: Layout,
    yaw: Vec<f32>,
    positions: Vec<Option<Point2D>>,
    moved: Option<(usize, (f64, f64))>,
    focus: Option<Focus>,
    travel: Option<Travel>,
    press: Option<Press>,
    pointer: Option<(f32, f32)>,
    profile: Profile,
}

impl Scene {
    pub(crate) fn new(count: usize) -> Self {
        Self {
            camera: Camera::default(),
            layout: Layout::new(count, Size2D::from_f64(1., 1.)),
            yaw: vec![0.; count],
            positions: vec![None; count],
            moved: None,
            focus: None,
            travel: None,
            press: None,
            pointer: None,
            profile: Profile::Hidden,
        }
    }

    pub(crate) fn set_positions(&mut self, positions: Vec<Option<Point2D>>) {
        let count = self.yaw.len();
        self.positions = (0..count)
            .map(|index| positions.get(index).copied().flatten())
            .collect();
    }

    pub(crate) fn take_moved(&mut self) -> Option<(usize, (f64, f64))> {
        self.moved.take()
    }

    fn center(&self, index: usize) -> Point2D {
        self.positions
            .get(index)
            .copied()
            .flatten()
            .unwrap_or_else(|| self.layout.centers[index])
    }

    pub(crate) fn resize(&mut self, w: f32, h: f32) {
        let viewport = Size2D::from_f64(w.into(), h.into());
        if viewport.is_empty() || viewport == self.layout.viewport {
            return;
        }
        self.layout = Layout::new(self.yaw.len(), viewport);
        self.profile.hide();
        self.press = None;
        if let Some(index) = self.focused() {
            let target = self.layout.close_up(self.center(index), Fixed::ZERO);
            if let Some(travel) = &mut self.travel {
                travel.to = target;
            } else {
                self.camera = target;
            }
        }
    }

    pub(crate) fn restore_view(&mut self, camera: Camera, focused: Option<usize>) {
        self.camera = camera;
        self.travel = None;
        self.profile = Profile::Hidden;
        self.press = None;
        self.focus = focused
            .filter(|index| *index < self.yaw.len())
            .map(|index| Focus {
                index,
                previous: self.camera.clone(),
            });
    }

    pub(crate) fn camera(&self) -> &Camera {
        &self.camera
    }

    pub(crate) fn spots(&self) -> Vec<Spot> {
        let side = (self.layout.side * self.camera.scale.to_f64()) as f32;
        let mut spots: Vec<_> = self
            .layout
            .centers
            .iter()
            .enumerate()
            .map(|(index, _)| {
                let at = self
                    .camera
                    .world_to_screen(self.center(index), self.layout.viewport);
                Spot {
                    index,
                    x: at.x.to_f32(),
                    y: at.y.to_f32(),
                    side,
                }
            })
            .collect();
        spots.sort_unstable_by(|a, b| a.y.total_cmp(&b.y).then(a.index.cmp(&b.index)));
        spots
    }

    pub(crate) fn yaw(&self, index: usize) -> f32 {
        self.yaw.get(index).copied().unwrap_or_default()
    }

    pub(crate) fn hover(&self) -> Option<usize> {
        match self.profile {
            Profile::Visible(index) => Some(index),
            _ => None,
        }
    }

    pub(crate) fn focused(&self) -> Option<usize> {
        self.focus.as_ref().map(|focus| focus.index)
    }

    pub(crate) fn moving(&self) -> bool {
        self.travel.is_some()
    }
}

impl Scene {
    fn track(&mut self, x: f32, y: f32) -> bool {
        if !x.is_finite() || !y.is_finite() {
            self.press = None;
            return false;
        }
        self.pointer = Some((x, y));
        true
    }

    pub(crate) fn down(&mut self, x: f32, y: f32, hit: Option<usize>) {
        self.profile.hide();
        self.moved = None;
        if !self.track(x, y) {
            return;
        }
        self.press = hit.is_none_or(|i| i < self.yaw.len()).then_some(Press {
            hit,
            last: (x, y),
            dragging: false,
        });
    }

    pub(crate) fn motion(&mut self, x: f32, y: f32, hit: Option<usize>) {
        // GPUI may replay the last pointer position after a redraw.
        if self.pointer == Some((x, y)) || !self.track(x, y) {
            return;
        }
        if self.press.is_some() {
            self.drag(x, y);
            return;
        }
        if self.moving() {
            return;
        }
        let hit = hit.filter(|&index| index < self.yaw.len());
        if matches!(self.profile, Profile::AwaitExit(index) if hit == Some(index)) {
            return;
        }
        self.profile = hit.map_or(Profile::Hidden, Profile::Visible);
    }

    fn drag(&mut self, x: f32, y: f32) {
        let Some(press) = &mut self.press else { return };
        let dx = x - press.last.0;
        let dy = y - press.last.1;
        if !press.dragging && dx.hypot(dy) < DRAG_THRESHOLD {
            return;
        }
        press.dragging = true;
        press.last = (x, y);
        match press.hit {
            Some(index) if self.focus.is_some() => {
                self.yaw[index] = (self.yaw[index] + dx * 0.012) % std::f32::consts::TAU;
            }
            Some(index) => {
                let scale = self.camera.scale.to_f64().max(1e-6);
                let center = self.center(index);
                let next = Point2D::from_f64(
                    center.x.to_f64() + f64::from(dx) / scale,
                    center.y.to_f64() + f64::from(dy) / scale,
                );
                self.positions[index] = Some(next);
                self.moved = Some((index, (next.x.to_f64(), next.y.to_f64())));
            }
            None => {
                self.travel = None;
                self.camera
                    .pan_by_screen_delta(Vector2D::from_f64(dx.into(), dy.into()));
            }
        }
    }

    pub(crate) fn up(&mut self, x: f32, y: f32, hit: Option<usize>, now: Instant) {
        if !self.track(x, y) {
            return;
        }
        self.drag(x, y);
        let Some(press) = self.press.take() else {
            return;
        };
        if press.dragging || press.hit != hit {
            return;
        }
        if let Some(index) = hit {
            self.profile = Profile::AwaitExit(index);
            if let Some(focus) = &mut self.focus {
                focus.index = index;
            } else {
                let previous = self
                    .travel
                    .take()
                    .map_or_else(|| self.camera.clone(), |travel| travel.to);
                self.focus = Some(Focus { index, previous });
            }
            self.animate(
                self.layout.close_up(self.center(index), self.camera.scale),
                now,
            );
        } else {
            self.reset(now);
        }
    }

    pub(crate) fn leave(&mut self) {
        self.profile = Profile::Hidden;
        self.pointer = None;
        self.press = None;
    }

    pub(crate) fn scroll_zoom(&mut self, x: f32, y: f32, delta: gpui_kit::ScrollDelta) -> bool {
        if !x.is_finite() || !y.is_finite() {
            return false;
        }
        let viewport = self.layout.viewport;
        let mut next = self.camera.clone();
        if pg_canvas_ui::viewport::scroll_zoom(
            &mut next,
            (viewport.width.to_f32(), viewport.height.to_f32()),
            Point2D::from_f64(x.into(), y.into()),
            delta,
            false,
            100,
        )
        .is_none()
        {
            return false;
        }
        if next.scale < Fixed::from_f64(0.25) {
            self.wheel(x, y, 0.25 / self.camera.scale.to_f32());
        } else if self.track(x, y) {
            self.begin_zoom(x, y);
            self.camera = next;
        }
        true
    }
    fn begin_zoom(&mut self, x: f32, y: f32) {
        self.profile.hide();
        self.travel = None;
        if let Some(press) = &mut self.press {
            press.dragging = true;
            press.last = (x, y);
        }
    }
    pub(crate) fn wheel(&mut self, x: f32, y: f32, factor: f32) {
        if !factor.is_finite() || factor <= 0. || factor == 1. || !self.track(x, y) {
            return;
        }
        self.begin_zoom(x, y);
        self.camera.zoom_at_screen(
            Point2D::from_f64(x.into(), y.into()),
            Fixed::from_f32(factor),
            self.layout.viewport,
        );
    }

    pub(crate) fn reset(&mut self, now: Instant) {
        self.profile = Profile::Hidden;
        self.press = None;
        if let Some(focus) = self.focus.take() {
            self.animate(focus.previous, now);
        }
    }

    fn animate(&mut self, to: Camera, start: Instant) {
        self.travel = (self.camera != to).then(|| Travel {
            from: self.camera.clone(),
            to,
            start,
        });
    }

    pub(crate) fn tick(&mut self, now: Instant) -> bool {
        let Some(travel) = &self.travel else {
            return false;
        };
        let elapsed = now.saturating_duration_since(travel.start);
        if elapsed >= TRAVEL_TIME {
            self.camera = travel.to.clone();
            self.travel = None;
            return false;
        }
        let t = elapsed.as_secs_f64() / TRAVEL_TIME.as_secs_f64();
        let t = t * t * (3. - 2. * t);
        let from = &travel.from;
        let to = &travel.to;
        let scale = from.scale.to_f64() * (1. - t) + to.scale.to_f64() * t;
        // Interpolate in screen space so the subject never overshoots the center.
        let weight = to.scale.to_f64() * t / scale;
        let blend =
            |a: Fixed, b: Fixed| Fixed::from_f64(a.to_f64() * (1. - weight) + b.to_f64() * weight);
        self.camera.scale = Fixed::from_f64(scale);
        self.camera.center = Point2D::new(
            blend(from.center.x, to.center.x),
            blend(from.center.y, to.center.y),
        );
        true
    }
}

#[cfg(test)]
mod tests;

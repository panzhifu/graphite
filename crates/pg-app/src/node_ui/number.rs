use super::{Hit, property, rect};
use crate::app_state::AppState;
use pg_model::{
    AttrValue, DocumentId, Fixed, Node, NodeFlags, NodeId, Point2D, Rect, ResolvedCommand,
};

/// Values and limits use integer units of 10^(-decimals).
#[derive(Clone, Copy)]
pub(crate) struct Number {
    pub key: &'static str,
    pub label: &'static str,
    pub min: i32,
    pub max: i32,
    pub step: i32,
    pub default: i32,
    pub decimals: u8,
    pub slider: bool,
}

pub(super) struct Parts {
    pub minus: Rect,
    pub input: Rect,
    pub plus: Rect,
    pub track: Rect,
}

pub(super) fn parts(r: Rect) -> Parts {
    let x = r.min().x.to_f64();
    let end = r.max().x.to_f64();
    let y = r.min().y.to_f64();
    let width = r.size.width.to_f64();
    let compact = width < 208.;
    let left = if compact { x } else { end - 148. };
    let top = if compact { y + 20. } else { y + 2. };
    let button = if compact { 24. } else { 30. };
    Parts {
        minus: rect(left, top, button, 30.),
        input: rect(
            left + button + 4.,
            top,
            end - left - 2. * (button + 4.),
            30.,
        ),
        plus: rect(end - button, top, button, 30.),
        track: rect(x + 9., top + 34., width - 18., 20.),
    }
}

impl Number {
    pub(super) fn format(self, value: i32) -> String {
        let places = usize::from(self.decimals);
        if places == 0 {
            return value.to_string();
        }
        let digits = format!("{:0width$}", value.unsigned_abs(), width = places + 1);
        let (whole, fraction) = digits.split_at(digits.len() - places);
        let sign = if value < 0 { "-" } else { "" };
        format!("{sign}{whole}.{fraction}")
    }

    pub(super) fn parse(self, raw: &str) -> Result<i32, String> {
        let invalid = || {
            let label = super::note::label(self.label);
            let (min, max, step) = (
                self.format(self.min),
                self.format(self.max),
                self.format(self.step),
            );
            match crate::i18n::current() {
                crate::i18n::Language::Chinese => {
                    format!("{label}请输入 {min} 至 {max} 之间的数，步长 {step}")
                }
                crate::i18n::Language::English => {
                    format!("{label} must be between {min} and {max} in steps of {step}.")
                }
            }
        };
        let raw = raw.trim();
        let unsigned = raw.strip_prefix(['-', '+']).unwrap_or(raw);
        let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
        if whole.is_empty() && fraction.is_empty()
            || !whole
                .bytes()
                .chain(fraction.bytes())
                .all(|b| b.is_ascii_digit())
        {
            return Err(invalid());
        }
        let fraction = fraction.trim_end_matches('0');
        let places = usize::from(self.decimals);
        if fraction.len() > places {
            return Err(invalid());
        }
        let sign = if raw.starts_with('-') { "-" } else { "" };
        let scaled = format!("{sign}{whole}{fraction:0<places$}");
        let value = scaled.parse::<i32>().map_err(|_| invalid())?;
        if !(self.min..=self.max).contains(&value)
            || (i64::from(value) - i64::from(self.min)) % i64::from(self.step) != 0
        {
            return Err(invalid());
        }
        Ok(value)
    }
    pub(super) fn read(self, node: &Node) -> i32 {
        node.attributes
            .get(self.key)
            .and_then(AttrValue::as_int)
            .and_then(|v| i32::try_from(v).ok())
            .unwrap_or(self.default)
            .clamp(self.min, self.max)
    }
    pub(super) fn ratio(self, value: i32) -> f64 {
        (f64::from(value) - f64::from(self.min)) / (f64::from(self.max) - f64::from(self.min))
    }
    fn at(self, track: Rect, x: Fixed) -> i32 {
        let ratio = ((x - track.min().x).to_f64() / track.size.width.to_f64()).clamp(0., 1.);
        let ticks = (i64::from(self.max) - i64::from(self.min)) / i64::from(self.step);
        (i64::from(self.min) + (ratio * ticks as f64).round() as i64 * i64::from(self.step)) as i32
    }
    pub(super) fn change(self, node: &Node, id: NodeId, value: i32) -> Option<ResolvedCommand> {
        (self.read(node) != value).then(|| property(id, self.key, AttrValue::Int(i64::from(value))))
    }
    pub(super) fn hit(
        self,
        doc: DocumentId,
        id: NodeId,
        node: &Node,
        r: Rect,
        at: Point2D,
    ) -> Option<Hit> {
        let p = parts(r);
        if p.input.contains(at) {
            return Some(Hit::Edit(id, self.key));
        }
        if self.slider && at.y >= p.track.min().y {
            let track = p
                .track
                .translate(Point2D::ORIGIN.vector_to(node.transform.position));
            return Some(Hit::Slide(SliderDrag {
                doc,
                id,
                number: self,
                track,
                value: self.at(p.track, at.x),
            }));
        }
        let current = self.read(node);
        let next = if p.minus.contains(at) {
            current.saturating_sub(self.step).max(self.min)
        } else if p.plus.contains(at) {
            current.saturating_add(self.step).min(self.max)
        } else {
            return None;
        };
        Some(Hit::Submit(
            id,
            self.change(node, id, next).into_iter().collect(),
        ))
    }
}

#[derive(Clone, Copy)]
pub(crate) struct SliderDrag {
    doc: DocumentId,
    pub(super) id: NodeId,
    pub(super) number: Number,
    track: Rect,
    pub(super) value: i32,
}

impl AppState {
    pub(crate) fn move_slider(&mut self, point: Point2D) -> bool {
        let Some(slider) = self.slider.as_mut() else {
            return false;
        };
        slider.value = slider.number.at(slider.track, point.x);
        true
    }
    pub(crate) fn release_slider(&mut self, point: Point2D) -> bool {
        let Some(slider) = self.slider.take() else {
            return false;
        };
        if self.document.id == slider.doc
            && let Some(node) = self.document.nodes().get(slider.id)
            && !node.flags.contains(NodeFlags::LOCKED)
            && !node.flags.contains(NodeFlags::HIDDEN)
            && let Some(cmd) =
                slider
                    .number
                    .change(node, slider.id, slider.number.at(slider.track, point.x))
        {
            self.submit_payload(cmd);
        }
        true
    }
}

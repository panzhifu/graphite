use super::{EmployeeView, Spot, notice_dimensions};
use gpui_kit::{
    Context, FontWeight,
    component::{ActiveTheme, h_flex, v_flex},
    div,
    prelude::*,
    px,
};

#[derive(Clone, Copy)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Rect {
    fn overlap(self, b: Self) -> f32 {
        let dx = (self.x + self.w).min(b.x + b.w) - self.x.max(b.x);
        let dy = (self.y + self.h).min(b.y + b.h) - self.y.max(b.y);
        dx.max(0.) * dy.max(0.)
    }
}

const PAD: f32 = 16.;
const HEIGHT: f32 = 334.;

fn placement((width, height): (f32, f32), subject: Rect, obstacles: &[Rect]) -> Rect {
    let cx = subject.x + subject.w * 0.5;
    let cy = subject.y + subject.h * 0.5;
    let room = subject.x.max(width - subject.x - subject.w) - 2. * PAD;
    let w = room.clamp(192., 324.).min((width - 2. * PAD).max(0.));
    let h = HEIGHT.min((height - 2. * PAD).max(0.));
    let right = subject.x + subject.w + PAD;
    let left = subject.x - PAD - w;
    let center = cy - h * 0.5;
    let below = subject.y + subject.h + PAD;
    let above = subject.y - PAD - h;
    let mut best = Rect {
        x: PAD,
        y: PAD,
        w,
        h,
    };
    let mut cost = f32::INFINITY;
    for (x, y) in [
        (right, center),
        (left, center),
        (right, PAD),
        (left, PAD),
        (right, height - PAD - h),
        (left, height - PAD - h),
        (cx - w * 0.5, above),
        (cx - w * 0.5, below),
    ] {
        let r = Rect {
            x: x.clamp(PAD, (width - PAD - w).max(PAD)),
            y: y.clamp(PAD, (height - PAD - h).max(PAD)),
            w,
            h,
        };
        let distance = (r.x + w * 0.5 - cx).hypot(r.y + h * 0.5 - cy);
        let score = 100. * r.overlap(subject)
            + obstacles.iter().map(|&o| r.overlap(o)).sum::<f32>()
            + distance;
        if score < cost {
            best = r;
            cost = score;
        }
    }
    // On short displays the clear space is often below the middle person.
    if width >= 680.
        && best.overlap(subject) + obstacles.iter().map(|&o| best.overlap(o)).sum::<f32>() > 0.
    {
        let short = Rect {
            x: (width - 342.) * 0.5,
            y: height - 208. - PAD,
            w: 342.,
            h: 208.,
        };
        if short.y >= PAD
            && short.overlap(subject) == 0.
            && obstacles.iter().all(|&other| short.overlap(other) == 0.)
        {
            return short;
        }
    }
    best
}

impl EmployeeView {
    fn footprint(&self, s: Spot) -> Rect {
        if let Some(frame) = self.cache.get(s.index) {
            Rect {
                x: s.x + s.side * frame.left,
                y: s.y + s.side * frame.top,
                w: s.side * (frame.right - frame.left),
                h: s.side * (frame.bottom - frame.top) + 50.,
            }
        } else {
            let (w, h) = notice_dimensions(s);
            Rect {
                x: s.x - w * 0.5,
                y: s.y - h * 0.5,
                w,
                h: h + 50.,
            }
        }
    }

    pub(super) fn profile(
        &self,
        spot: Spot,
        spots: &[Spot],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let others: Vec<_> = spots
            .iter()
            .filter(|s| s.index != spot.index)
            .map(|&s| self.footprint(s))
            .collect();
        let pos = placement(self.viewport, self.footprint(spot), &others);
        let compact = pos.w < 280.;
        let short = pos.h == 208.;
        let theme = cx.theme().clone();
        let p = &self.employees[spot.index];
        let row = |label: &'static str, value: String| {
            h_flex()
                .w_full()
                .items_start()
                .gap(px(9.))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(theme.muted_foreground)
                        .child(label),
                )
                .child(div().flex_1().min_w_0().line_clamp(2).child(value))
        };
        let (title, intent) = if let Some(reason) = self.model_error(spot.index) {
            (
                "形象暂不可用".into(),
                format!("{reason}。请核对工号与 GLB 文件后重新读取。"),
            )
        } else if let Some(model) = p.model.as_ref() {
            (
                format!("形象 · {}", model.title()),
                model.intent().to_string(),
            )
        } else {
            ("暂无形象".into(), "请检查形象文件。".into())
        };
        let status = div()
            .rounded(px(6.))
            .px(px(7.))
            .py(px(2.))
            .text_size(px(12.))
            .line_height(px(18.))
            .bg(theme.primary.alpha(0.09))
            .text_color(theme.primary)
            .child(p.status.clone());
        let achievements = match p.reviews {
            0 => "暂无评审记录".to_string(),
            n => format!("{n} 条评审记录"),
        };
        let mut card = v_flex()
            .id("employee-profile")
            .absolute()
            .left(px(pos.x))
            .top(px(pos.y))
            .w(px(pos.w))
            .max_h(px(pos.h))
            .rounded(px(16.))
            .shadow_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .overflow_hidden()
            .p(px(if short || compact { 12. } else { 18. }))
            .gap(px(if short {
                5.
            } else if compact {
                8.
            } else {
                10.
            }))
            .text_size(px(if compact || short { 12. } else { 13. }))
            .line_height(px(if short { 17. } else { 19. }))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(9.))
                    .child(
                        div()
                            .text_size(px(19.))
                            .line_height(px(26.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(p.name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child(p.display_number.clone()),
                    )
                    .child(status),
            )
            .child(
                div()
                    .line_clamp(2)
                    .font_weight(FontWeight::MEDIUM)
                    .child(format!("{} · {}", p.department, p.title)),
            );
        if short {
            card = card
                .child(div().text_color(theme.muted_foreground).child(format!(
                    "{} 入职  ·  向 {} 汇报  ·  {}",
                    p.start_date, p.reports_to, achievements
                )))
                .child(self.skills_row(p, cx));
        } else {
            card = card.child(div().h(px(1.)).bg(theme.border).w_full()).child(
                v_flex()
                    .gap(px(5.))
                    .w_full()
                    .child(row("入职", p.start_date.clone()))
                    .child(row("汇报", p.reports_to.clone()))
                    .child(self.skills_row(p, cx))
                    .child(row("实绩", achievements)),
            );
        }
        card.child(
            v_flex()
                .w_full()
                .rounded(px(10.))
                .bg(theme.muted.alpha(0.54))
                .p(px(if short || compact { 6. } else { 10. }))
                .gap(px(4.))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_clamp(1)
                        .child(title),
                )
                .child(div().line_clamp(if compact { 4 } else { 3 }).child(intent)),
        )
    }

    fn skills_row(
        &self,
        person: &pg_employee::directory::Employee,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let mut chips = h_flex().flex_1().min_w_0().flex_wrap().gap(px(4.));
        if person.skill_ids.is_empty() {
            chips = chips.child(div().text_color(theme.muted_foreground).child("暂无记录"));
        }
        for (index, skill_id) in person.skill_ids.iter().enumerate() {
            let label = person
                .skills
                .get(index)
                .cloned()
                .unwrap_or_else(|| skill_id.clone());
            let skill_id = skill_id.clone();
            let label_for_open = label.clone();
            chips = chips.child(
                div()
                    .id(gpui_kit::ElementId::named_usize("profile-skill", index))
                    .occlude()
                    .flex_shrink_0()
                    .cursor_pointer()
                    .rounded(px(5.))
                    .px(px(5.))
                    .py(px(1.))
                    .text_size(px(12.))
                    .bg(theme.primary.alpha(0.08))
                    .text_color(theme.primary)
                    .hover(|style| style.bg(theme.primary.alpha(0.16)))
                    .child(label)
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.open_skill_document(&skill_id, Some(&label_for_open), window, cx);
                    })),
            );
        }
        h_flex()
            .w_full()
            .items_start()
            .gap(px(9.))
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(theme.muted_foreground)
                    .child("技能"),
            )
            .child(chips)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_avoids_focused_model_and_canvas_edges() {
        for (w, h, side) in [(784., 500., 400.), (1204., 760., 634.), (1600., 900., 740.)] {
            for center in [0., w * 0.5, w] {
                let subject = Rect {
                    x: center - side * 0.4,
                    y: 24.,
                    w: side * 0.8,
                    h: side,
                };
                let card = placement((w, h), subject, &[]);
                assert_eq!(card.overlap(subject), 0.);
                assert!(card.x >= PAD && card.x + card.w <= w - PAD);
                assert!(card.y >= PAD && card.y + card.h <= h - PAD);
            }
        }
    }
}

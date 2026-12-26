use super::{
    EmployeeView,
    organization::{Management, ManagementEvent},
    store::EmployeeStore as _,
};
use gpui_kit::{
    Context, IntoElement, TestSupportExt, Window,
    assets::IconName,
    component::{ActiveTheme, Icon, h_flex},
    div,
    prelude::*,
    px,
};
use std::time::Instant;

impl EmployeeView {
    pub(super) fn panel_buttons(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let bg = t.muted;
        div()
            .id("open-organization")
            .absolute()
            .top(px(16.))
            .left(px(18.))
            .occlude()
            .rounded(px(10.))
            .bg(t.background)
            .border_1()
            .border_color(t.border)
            .shadow_sm()
            .h(px(36.))
            .px(px(13.))
            .flex()
            .gap_2()
            .items_center()
            .cursor_pointer()
            .text_size(px(13.))
            .child(Icon::new(IconName::Network).size(px(16.)))
            .child("组织管理")
            .hover(move |s| s.bg(bg))
            .on_click(cx.listener(|view, _, window, cx| view.open_panel(window, cx)))
            .test_support()
    }

    fn open_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(company) = self.pilot.as_ref().and_then(|p| p.store.clone()) else {
            return;
        };
        self.reset(cx);
        self.scene.leave();
        self.focus.focus(window, cx);
        let panel = cx.new(|cx| Management::new(company, window, cx));
        cx.subscribe_in(
            &panel,
            window,
            |view, source, event: &ManagementEvent, window, cx| {
                if view.panel.as_ref() != Some(source) {
                    return;
                }
                match event {
                    ManagementEvent::Close => view.close_panel(None, window, cx),
                    ManagementEvent::Employee(id) => view.close_panel(Some(id.clone()), window, cx),
                    ManagementEvent::Refresh => view.refresh_people(None, window, cx),
                }
            },
        )
        .detach();
        self.panel = Some(panel);
        cx.notify();
    }
    pub(super) fn close_panel(
        &mut self,
        employee: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.panel = None;
        self.focus.focus(window, cx);
        self.refresh_people(employee, window, cx);
        cx.notify();
    }

    fn refresh_people(
        &mut self,
        employee: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(company) = self.pilot.as_ref().and_then(|p| p.store.clone()) else {
            return;
        };
        self.refresh_id += 1;
        let request = self.refresh_id;
        cx.spawn_in(window, async move |this, cx| {
            let people = cx
                .background_executor()
                .spawn(async move { company.employees() })
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                if view.refresh_id != request {
                    return;
                }
                match people {
                    Err(error) => view.error = Some(error),
                    Ok(people) => {
                        view.error = None;
                        view.employees = people;
                        view.cache.clear(cx);
                        view.scene = EmployeeView::scene_for(&view.employees);
                        view.scene.resize(view.viewport.0, view.viewport.1);
                        if let Some(id) = employee
                            && let Some(index) = view.employees.iter().position(|p| p.id == id)
                            && let Some(spot) =
                                view.scene.spots().iter().find(|spot| spot.index == index)
                            && let Some(pilot) = &mut view.pilot
                        {
                            view.scene.down(spot.x, spot.y, Some(index));
                            view.scene.up(spot.x, spot.y, Some(index), Instant::now());
                            pilot.show(view.employees.get(index), window, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl EmployeeView {
    pub(super) fn zoom_controls(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
}

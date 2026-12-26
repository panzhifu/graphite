use super::{
    EmployeeView,
    organization::{Management, ManagementEvent},
    store::EmployeeStore as _,
};
use gpui_kit::{
    Context, TestSupportExt, Window,
    assets::IconName,
    component::{ActiveTheme, Icon},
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

use super::{
    BAR, EmployeeView,
    asset_panel::{AssetPanel, AssetPanelEvent},
    document_panel::{DocumentCanvas, DocumentPanel, DocumentPanelEvent},
    organization::{Management, ManagementEvent},
    plugin_panel::{PluginPanel, PluginPanelEvent},
    project_canvas::{ProjectCanvas, ProjectCanvasEvent},
    project_diff::{ProjectDiffPanel, ProjectDiffPanelEvent},
    skill_market_panel::{SkillMarketPanel, SkillMarketPanelEvent},
    store::EmployeeStore as _,
    task_panel::{TaskPanel, TaskPanelEvent},
};
use gpui_kit::{
    App, Context, FontWeight, IntoElement, TestSupportExt, Window,
    assets::IconName,
    component::{ActiveTheme, Icon, TitleBar, h_flex},
    div, img,
    prelude::*,
    px,
};
use std::time::Instant;

impl EmployeeView {
    pub(super) fn panel_buttons(&self, cx: &Context<Self>) -> impl IntoElement {
        h_flex()
            .id("employee-panel-buttons")
            .absolute()
            .top(px(16.))
            .left(px(18.))
            .occlude()
            .gap_2()
            .child(panel_button(
                "open-organization",
                IconName::Network,
                "组织管理",
                cx,
                |view, window, cx| view.open_panel(window, cx),
            ))
    }

    pub(super) fn open_tasks_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.task_panel.is_some() {
            return;
        }
        self.reset(cx);
        self.scene.leave();
        self.focus.focus(window, cx);
        let panel = cx.new(|cx| TaskPanel::new(window, cx));
        cx.subscribe_in(
            &panel,
            window,
            |view, source, event: &TaskPanelEvent, window, cx| {
                if view.task_panel.as_ref() != Some(source) {
                    return;
                }
                if matches!(event, TaskPanelEvent::Close) {
                    view.close_side_panels(None, window, cx);
                }
            },
        )
        .detach();
        self.task_panel = Some(panel);
        cx.notify();
    }

    pub(super) fn open_plugin_panels(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.plugin_panel.is_some() {
            return;
        }
        self.reset(cx);
        self.scene.leave();
        self.focus.focus(window, cx);
        let panel = cx.new(|cx| PluginPanel::new(window, cx));
        cx.subscribe_in(
            &panel,
            window,
            |view, source, event: &PluginPanelEvent, window, cx| {
                if view.plugin_panel.as_ref() != Some(source) {
                    return;
                }
                if matches!(event, PluginPanelEvent::Close) {
                    view.close_side_panels(None, window, cx);
                }
            },
        )
        .detach();
        self.plugin_panel = Some(panel);
        cx.notify();
    }

    pub(super) fn open_skill_market_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reset(cx);
        self.scene.leave();
        self.focus.focus(window, cx);
        let panel = cx.new(|cx| SkillMarketPanel::new(window, cx));
        cx.subscribe_in(
            &panel,
            window,
            |view, source, event: &SkillMarketPanelEvent, window, cx| {
                if view.skill_market_panel.as_ref() != Some(source) {
                    return;
                }
                if matches!(event, SkillMarketPanelEvent::Close) {
                    view.close_side_panels(None, window, cx);
                }
            },
        )
        .detach();
        self.skill_market_panel = Some(panel);
        cx.notify();
    }

    pub(super) fn open_assets_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reset(cx);
        self.scene.leave();
        self.focus.focus(window, cx);
        let panel = cx.new(|cx| AssetPanel::new(window, cx));
        cx.subscribe_in(
            &panel,
            window,
            |view, source, event: &AssetPanelEvent, window, cx| {
                if view.asset_panel.as_ref() != Some(source) {
                    return;
                }
                if matches!(event, AssetPanelEvent::Close) {
                    view.close_side_panels(None, window, cx);
                }
            },
        )
        .detach();
        self.asset_panel = Some(panel);
        cx.notify();
    }

    pub(super) fn open_projects_canvas(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.panel = None;
        self.task_panel = None;
        self.document_panel = None;
        self.project_diff = None;
        self.focus.focus(window, cx);
        let canvas = cx.new(|cx| ProjectCanvas::new(window, cx));
        cx.subscribe_in(
            &canvas,
            window,
            |view, source, event: &ProjectCanvasEvent, window, cx| {
                if view.project_canvas.as_ref() != Some(source) {
                    return;
                }
                let ProjectCanvasEvent::Open(project) = event;
                view.open_project_diff(project.clone(), window, cx);
            },
        )
        .detach();
        self.project_canvas = Some(canvas);
        cx.notify();
    }

    fn open_project_diff(
        &mut self,
        project: pg_employee::directory::compat::Project,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .project_diff
            .as_ref()
            .is_some_and(|panel| panel.read(cx).matches_project(&project.project_id))
        {
            return;
        }
        let panel = cx.new(|cx| ProjectDiffPanel::new(project, window, cx));
        cx.subscribe_in(
            &panel,
            window,
            |view, source, event: &ProjectDiffPanelEvent, window, cx| {
                if view.project_diff.as_ref() != Some(source) {
                    return;
                }
                if matches!(event, ProjectDiffPanelEvent::Close) {
                    view.close_project_diff(cx);
                    view.focus.focus(window, cx);
                }
            },
        )
        .detach();
        self.project_diff = Some(panel);
        cx.notify();
    }

    pub(super) fn close_project_diff(&mut self, cx: &mut Context<Self>) {
        self.project_diff = None;
        cx.notify();
    }

    pub(super) fn open_documents_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_documents_panel_at(None, window, cx);
    }

    pub(super) fn open_skills_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reset(cx);
        self.scene.leave();
        self.focus.focus(window, cx);
        self.show_document_panel_at(DocumentCanvas::Skills, None, window, cx);
    }

    pub(super) fn open_skill_document(
        &mut self,
        skill_id: &str,
        label: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root = pg_config::FileConfigStore::default_directory();
        match crate::company_workbench::skill_store::ensure_skill(&root, skill_id, label) {
            Ok(document) => {
                // Switch only the right-side card: keep the employee canvas,
                // selection, drawer state and chat untouched.
                self.show_document_panel_at(
                    DocumentCanvas::Skills,
                    Some(document.document_id),
                    window,
                    cx,
                );
            }
            Err(error) => {
                self.error = Some(format!("打开技能文档失败 · {error}"));
                cx.notify();
            }
        }
    }

    fn show_document_panel_at(
        &mut self,
        canvas: DocumentCanvas,
        selected: Option<pg_model::NodeId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.panel = None;
        self.task_panel = None;
        self.asset_panel = None;
        self.skill_market_panel = None;
        self.focus.focus(window, cx);
        let panel = cx.new(|cx| DocumentPanel::new_with_selection(window, canvas, selected, cx));
        cx.subscribe_in(
            &panel,
            window,
            |view, source, event: &DocumentPanelEvent, window, cx| {
                if view.document_panel.as_ref() != Some(source) {
                    return;
                }
                match event {
                    DocumentPanelEvent::Close => view.close_side_panels(None, window, cx),
                    DocumentPanelEvent::OpenSkillMarket => view.open_skill_market_panel(window, cx),
                }
            },
        )
        .detach();
        self.document_panel = Some(panel);
        cx.notify();
    }

    fn open_documents_panel_at(
        &mut self,
        selected: Option<pg_model::NodeId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reset(cx);
        self.scene.leave();
        self.focus.focus(window, cx);
        self.show_document_panel_at(DocumentCanvas::Documents, selected, window, cx);
    }

    pub(super) fn close_side_panels(
        &mut self,
        employee: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.panel = None;
        self.task_panel = None;
        self.document_panel = None;
        self.asset_panel = None;
        self.skill_market_panel = None;
        self.plugin_panel = None;
        self.focus.focus(window, cx);
        if employee.is_some() {
            self.refresh_people(employee, window, cx);
        }
        cx.notify();
    }

    fn open_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel.is_some() {
            return;
        }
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

    pub(super) fn refresh_people(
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
                        let sync_target = employee.clone().or_else(|| {
                            view.scene
                                .focused()
                                .and_then(|index| view.employees.get(index))
                                .map(|person| person.id.clone())
                        });
                        if let Some(id) = sync_target
                            && let Some(index) = view.employees.iter().position(|p| p.id == id)
                            && let Some(spot) =
                                view.scene.spots().iter().find(|spot| spot.index == index)
                            && let Some(pilot) = &mut view.pilot
                        {
                            if employee.is_some() {
                                view.scene.down(spot.x, spot.y, Some(index));
                                view.scene.up(spot.x, spot.y, Some(index), Instant::now());
                                pilot.show(view.employees.get(index), window, cx);
                            } else {
                                pilot.sync_drawer_person(view.employees.get(index), cx);
                            }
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
    pub(super) fn title_bar(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        TitleBar::new()
            .h(px(BAR))
            .flex_shrink_0()
            .pl(px(18.))
            .bg(theme.background)
            .border_color(theme.border)
            .text_color(theme.foreground)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap(px(9.))
                    .overflow_hidden()
                    .child(img(self.logo.clone()).size(px(22.)).flex_shrink_0())
                    .child(
                        div()
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(15.))
                            .child("Graphite"),
                    )
                    .when(self.pilot.is_some(), |bar| {
                        bar.child(
                            h_flex()
                                .ml(px(4.))
                                .min_w_0()
                                .gap_2()
                                .text_size(px(12.))
                                .text_color(theme.muted_foreground)
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .whitespace_nowrap()
                                        .text_color(theme.foreground)
                                        .font_weight(FontWeight::MEDIUM)
                                        .rounded(px(6.))
                                        .px_2()
                                        .py_1()
                                        .bg(theme.info.alpha(0.14))
                                        .child("公司工作台"),
                                ),
                        )
                    }),
            )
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
        #[cfg(feature = "agent")]
        let bottom = if self.chat.active() { 96. } else { 18. };
        #[cfg(not(feature = "agent"))]
        let bottom = 18.;
        h_flex()
            .id("zoom-controls")
            .absolute()
            .bottom(px(bottom))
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

fn panel_button(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    cx: &Context<EmployeeView>,
    click: impl Fn(&mut EmployeeView, &mut Window, &mut Context<EmployeeView>) + 'static,
) -> impl IntoElement {
    let theme = cx.theme();
    let hover = theme.muted;
    div()
        .id(id)
        .occlude()
        .rounded(px(10.))
        .bg(theme.background)
        .border_1()
        .border_color(theme.border)
        .shadow_sm()
        .h(px(36.))
        .px(px(13.))
        .flex()
        .gap_2()
        .items_center()
        .cursor_pointer()
        .text_size(px(13.))
        .child(Icon::new(icon).size(px(16.)))
        .child(label)
        .hover(move |style| style.bg(hover))
        .on_click(cx.listener(move |view, _, window, cx| click(view, window, cx)))
        .test_support()
}

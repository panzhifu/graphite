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
use pg_employee::directory::Employee;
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
        self.panel = None;
        self.document_panel = None;
        self.asset_panel = None;
        self.skill_market_panel = None;
        self.plugin_panel = None;
        self.project_canvas = None;
        self.project_diff = None;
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
                    view.close_task_page(window, cx);
                }
            },
        )
        .detach();
        self.task_panel = Some(panel);
        cx.notify();
    }

    pub(super) fn close_task_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.task_panel = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn open_plugin_panels(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.plugin_panel.is_some() {
            return;
        }
        self.prepare_side_panel(cx);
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
        self.prepare_side_panel(cx);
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
        self.prepare_side_panel(cx);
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
        self.prepare_side_panel(cx);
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
        self.prepare_side_panel(cx);
        self.focus.focus(window, cx);
        self.show_document_panel_at(DocumentCanvas::Documents, selected, window, cx);
    }

    /// Pause the employee canvas while opening a side panel: hide the chat and
    /// close the profile drawer, but keep chat state, scene focus, camera and
    /// rendered model frames intact.
    pub(super) fn prepare_side_panel(&mut self, cx: &mut Context<Self>) {
        self.left_tab = super::left_panel::LeftTab::Chat;
        self.agent_task_panel = None;
        self.panel = None;
        self.task_panel = None;
        self.document_panel = None;
        self.asset_panel = None;
        self.skill_market_panel = None;
        self.plugin_panel = None;
        self.project_canvas = None;
        self.project_diff = None;
        #[cfg(feature = "agent")]
        self.detach_chat(cx);
        self.refresh_id += 1;
        if let Some(pilot) = &mut self.pilot {
            pilot.close();
        }
        self.pressed = None;
        self.scene.leave();
    }

    /// Apply a refreshed roster while preserving the current scene view and
    /// portrait cache whenever possible. Returns the new index of the focused
    /// employee, if one was focused before the update.
    pub(super) fn apply_people(
        &mut self,
        people: Vec<Employee>,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let focused_id = self
            .scene
            .focused()
            .and_then(|index| self.employees.get(index))
            .map(|person| person.id.clone());
        let same_order = self.employees.len() == people.len()
            && self
                .employees
                .iter()
                .zip(people.iter())
                .all(|(old, new)| old.id == new.id);
        if same_order {
            for (index, (old, new)) in self.employees.iter().zip(people.iter()).enumerate() {
                if old.avatar_hash != new.avatar_hash {
                    self.cache.invalidate(index, cx);
                }
            }
            self.employees = people;
            let positions = self
                .employees
                .iter()
                .map(|person| {
                    person
                        .position
                        .map(|(x, y)| pg_model::Point2D::from_f64(x, y))
                })
                .collect();
            self.scene.set_positions(positions);
            return focused_id
                .and_then(|id| self.employees.iter().position(|person| person.id == id));
        }
        let camera = self.scene.camera().clone();
        let focused = focused_id
            .as_ref()
            .and_then(|id| people.iter().position(|person| &person.id == id));
        self.employees = people;
        self.cache.clear(cx);
        self.scene = Self::scene_for(&self.employees);
        self.scene.resize(self.viewport.0, self.viewport.1);
        self.scene.restore_view(camera, focused);
        if focused_id.is_some() && focused.is_none() {
            if let Some(pilot) = &mut self.pilot {
                pilot.close();
            }
            #[cfg(feature = "agent")]
            self.detach_chat(cx);
        }
        focused
    }

    fn focus_employee_by_id(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.employees.iter().position(|person| person.id == id) else {
            return;
        };
        let Some(spot) = self
            .scene
            .spots()
            .into_iter()
            .find(|spot| spot.index == index)
        else {
            return;
        };
        self.scene.down(spot.x, spot.y, Some(index));
        self.scene.up(spot.x, spot.y, Some(index), Instant::now());
        if let Some(pilot) = &mut self.pilot {
            pilot.show(self.employees.get(index), window, cx);
        }
        #[cfg(feature = "agent")]
        self.open_chat(index, window, cx);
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
        if let Some(id) = employee {
            self.focus_employee_by_id(&id, window, cx);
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
        self.prepare_side_panel(cx);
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
        if let Some(id) = employee {
            self.focus_employee_by_id(&id, window, cx);
        }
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
                        let focused = view.apply_people(people, cx);
                        if let Some(id) = employee {
                            view.focus_employee_by_id(&id, window, cx);
                        } else if let Some(index) = focused {
                            let person = view.employees.get(index).cloned();
                            if let Some(pilot) = &mut view.pilot {
                                pilot.sync_drawer_person(person.as_ref(), cx);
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

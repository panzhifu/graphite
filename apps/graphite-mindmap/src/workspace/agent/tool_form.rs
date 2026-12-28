//! Panel-local state for the structured tool parameter entry.
//!
//! These entities live inside `agent::Panel`; they never enter `AppState` or
//! `CanvasTab`, and their values only feed the existing input box and send
//! flow. Selecting a tool or starting a new session resets them.

use gpui_kit::{
    AnyElement, App, Context, Entity, Focusable, ScrollHandle, Window,
    component::{
        ActiveTheme,
        button::Button,
        h_flex,
        input::{Input, InputState},
        v_flex,
    },
    div,
    prelude::*,
    px,
};
use pg_agent_core::ToolSpec;
use pg_canvas_ui::scroll::floating_scrollbar;

use super::Panel;
use super::tool_form_args::{ConnectNodesInput, command_preview, connect_nodes_arguments};
use crate::workspace::Workspace;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ToolFormKind {
    ConnectNodes,
    Other,
}

#[derive(Clone, Debug)]
pub(super) struct ToolChoice {
    pub(super) name: String,
    pub(super) description: String,
    pub(super) kind: ToolFormKind,
}

impl ToolChoice {
    fn new(spec: &ToolSpec) -> Self {
        Self {
            name: spec.name.clone(),
            description: spec.description.clone(),
            kind: if spec.name == "canvas.connect_nodes" {
                ToolFormKind::ConnectNodes
            } else {
                ToolFormKind::Other
            },
        }
    }
}

pub(super) struct ToolForm {
    pub(super) choices: Vec<ToolChoice>,
    selected: Option<ToolFormKind>,
    source: Entity<InputState>,
    target: Entity<InputState>,
    kind: Entity<InputState>,
    source_port: Entity<InputState>,
    target_port: Entity<InputState>,
    use_ports: bool,
    scroll: ScrollHandle,
}

impl ToolForm {
    pub(super) fn new(
        specs: Vec<ToolSpec>,
        window: &mut Window,
        cx: &mut Context<super::super::Workspace>,
    ) -> Self {
        let choices = specs.iter().map(ToolChoice::new).collect();
        let source = cx.new(|cx| InputState::new(window, cx).placeholder("source 节点 UUID"));
        let target = cx.new(|cx| InputState::new(window, cx).placeholder("target 节点 UUID"));
        let kind = cx.new(|cx| InputState::new(window, cx).placeholder("留空使用默认边类型"));
        let source_port = cx.new(|cx| InputState::new(window, cx).placeholder("默认 out"));
        let target_port = cx.new(|cx| InputState::new(window, cx).placeholder("默认 in"));
        Self {
            choices,
            selected: None,
            source,
            target,
            kind,
            source_port,
            target_port,
            use_ports: false,
            scroll: ScrollHandle::new(),
        }
    }

    /// Recreate the form from the latest registered tools and clear every
    /// field. No stale field crosses a session, document or cancellation.
    pub(super) fn reset(
        &mut self,
        specs: Vec<ToolSpec>,
        window: &mut Window,
        cx: &mut Context<super::super::Workspace>,
    ) {
        let fresh = Self::new(specs, window, cx);
        *self = fresh;
    }

    pub(super) fn selected(&self) -> Option<ToolFormKind> {
        self.selected
    }

    pub(super) fn select(
        &mut self,
        kind: ToolFormKind,
        window: &mut Window,
        cx: &mut Context<super::super::Workspace>,
    ) {
        if self.selected == Some(kind) {
            return;
        }
        self.clear_fields(window, cx);
        self.use_ports = false;
        self.selected = Some(kind);
        if kind == ToolFormKind::ConnectNodes {
            self.source.focus_handle(cx).focus(window, cx);
        }
    }

    pub(super) fn toggle_ports(&mut self) {
        self.use_ports = !self.use_ports;
    }

    pub(super) fn use_ports(&self) -> bool {
        self.use_ports
    }

    pub(super) fn source(&self) -> &Entity<InputState> {
        &self.source
    }

    pub(super) fn target(&self) -> &Entity<InputState> {
        &self.target
    }

    pub(super) fn kind(&self) -> &Entity<InputState> {
        &self.kind
    }

    pub(super) fn source_port(&self) -> &Entity<InputState> {
        &self.source_port
    }

    pub(super) fn target_port(&self) -> &Entity<InputState> {
        &self.target_port
    }

    pub(super) fn connect_nodes_input(&self, cx: &App) -> ConnectNodesInput {
        ConnectNodesInput {
            source: self.source.read(cx).value().to_string(),
            target: self.target.read(cx).value().to_string(),
            kind: self.kind.read(cx).value().to_string(),
            source_port: self.source_port.read(cx).value().to_string(),
            target_port: self.target_port.read(cx).value().to_string(),
            use_ports: self.use_ports,
        }
    }

    fn clear_fields(&mut self, window: &mut Window, cx: &mut Context<super::super::Workspace>) {
        for field in [
            &self.source,
            &self.target,
            &self.kind,
            &self.source_port,
            &self.target_port,
        ] {
            field.update(cx, |input, cx| input.set_value("", window, cx));
        }
    }
}

impl Panel {
    pub(super) fn tool_form_view(&self, cx: &Context<Workspace>) -> AnyElement {
        let form = self.tool_form.as_ref().expect("agent tool form");
        let mut list = v_flex().gap_1();
        for choice in &form.choices {
            list = list.child(tool_choice_view(choice, form.selected(), cx));
        }
        let mut view = v_flex()
            .gap_1()
            .child("结构化工具参数（只生成命令文本，不执行）")
            .child(
                div()
                    .relative()
                    .w_full()
                    .max_h(px(88.))
                    .child(
                        div()
                            .id("agent-tool-list-scroll")
                            .max_h(px(88.))
                            .overflow_y_scroll()
                            .track_scroll(&form.scroll)
                            .child(list),
                    )
                    .child(floating_scrollbar(&form.scroll, cx)),
            );
        if form.selected() == Some(ToolFormKind::ConnectNodes) {
            view = view.child(
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_1()
                            .child("source")
                            .child(Input::new(form.source())),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .child("target")
                            .child(Input::new(form.target())),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .child("kind")
                            .child(Input::new(form.kind())),
                    )
                    .child(
                        Button::new("agent-tool-ports-toggle")
                            .label(if form.use_ports() {
                                "端口模式 · 开"
                            } else {
                                "普通模式 · 无端口"
                            })
                            .on_click(cx.listener(|w, _, _, cx| {
                                if let Some(panel) = &mut w.agent {
                                    panel
                                        .tool_form
                                        .as_mut()
                                        .expect("agent tool form")
                                        .toggle_ports();
                                    cx.notify();
                                }
                            })),
                    )
                    .when(form.use_ports(), |v| {
                        v.child(
                            h_flex()
                                .gap_1()
                                .child("source_port")
                                .child(Input::new(form.source_port())),
                        )
                        .child(
                            h_flex()
                                .gap_1()
                                .child("target_port")
                                .child(Input::new(form.target_port())),
                        )
                    })
                    .child(
                        Button::new("agent-tool-preview")
                            .label("预览/填入输入框")
                            .on_click(
                                cx.listener(|w, _, window, cx| w.preview_tool_input(window, cx)),
                            ),
                    ),
            );
        }
        view.into_any_element()
    }
}

fn tool_choice_view(
    choice: &ToolChoice,
    selected: Option<ToolFormKind>,
    cx: &Context<Workspace>,
) -> AnyElement {
    let name = choice.name.clone();
    let selected = selected == Some(choice.kind);
    let label = if selected {
        format!("● {name}")
    } else {
        format!("○ {name}")
    };
    h_flex()
        .gap_1()
        .child(
            Button::new(format!("agent-tool-{name}"))
                .label(label)
                .on_click(cx.listener(move |w, _, window, cx| {
                    w.select_agent_tool(&name, window, cx);
                })),
        )
        .child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(choice.description.clone()),
        )
        .into_any_element()
}

impl Workspace {
    fn select_agent_tool(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = &mut self.agent else { return };
        let kind = panel
            .tool_form
            .as_ref()
            .and_then(|form| form.choices.iter().find(|c| c.name == name))
            .map(|c| c.kind);
        let Some(kind) = kind else { return };
        panel
            .tool_form
            .as_mut()
            .expect("agent tool form")
            .select(kind, window, cx);
        cx.notify();
    }

    fn preview_tool_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = &mut self.agent else { return };
        let Some(form) = panel.tool_form.as_ref() else {
            return;
        };
        if form.selected() != Some(ToolFormKind::ConnectNodes) {
            return;
        }
        let input = form.connect_nodes_input(cx);
        let arguments = connect_nodes_arguments(&input);
        let preview = command_preview("canvas.connect_nodes", &arguments);
        panel
            .input
            .update(cx, |field, cx| field.set_value(preview, window, cx));
        panel.input.focus_handle(cx).focus(window, cx);
        cx.notify();
    }
}

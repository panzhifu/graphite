//! Schema-driven Inspector: edit the selected node's name, transform, flags,
//! component fields and generic attributes, and invoke plugin-declared node
//! operations. All edits go through `AppState::submit_payload`.

use crate::app_state::AppState;
use gpui_kit::{
    App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, Render, Window,
    component::{
        ActiveTheme, Icon, Selectable, StyledExt,
        button::{Button, ButtonVariants as _},
        dock::{BasePanel, Panel, PanelEvent},
        h_flex,
        input::{Input, InputState},
    },
    div,
    prelude::*,
    px,
};
use pg_model::{AttrValue, AttributeTarget, ComponentId, FieldType, NodeFlags, NodeId};

/// Which value the shared quick-edit input writes on Enter.
#[derive(Clone, Debug, PartialEq, Eq)]
enum EditTarget {
    Name(NodeId),
    Position(NodeId),
    Size(NodeId),
    Attribute(NodeId, String),
    Component(NodeId, ComponentId, String, FieldType),
}

pub struct InspectorPanel {
    state: Entity<AppState>,
    focus_handle: FocusHandle,
    input: Entity<InputState>,
    edit_target: Option<EditTarget>,
}

impl InspectorPanel {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("值，回车提交"));
        Self {
            state,
            focus_handle: cx.focus_handle(),
            input,
            edit_target: None,
        }
    }

    fn set_target(
        &mut self,
        target: EditTarget,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit_target = Some(target);
        self.input
            .update(cx, |input, cx| input.set_value(value, window, cx));
        self.input.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.edit_target.take() else {
            return;
        };
        let value = self.input.read(cx).value().to_string();
        match target {
            EditTarget::Name(id) => self.state.update(cx, |state, _| {
                state.submit_payload(pg_model::ResolvedCommand::RenameNode { id, name: value });
            }),
            EditTarget::Position(id) => {
                let x = value.parse::<f64>().unwrap_or(0.0);
                if let Some(node) = self.state.read(cx).document.nodes().get(id) {
                    let mut transform = node.transform;
                    transform.position.x = pg_model::Fixed::from_f64(x);
                    self.state.update(cx, |state, _| {
                        state.submit_payload(pg_model::ResolvedCommand::SetTransform {
                            id,
                            transform,
                        });
                    });
                }
            }
            EditTarget::Size(id) => {
                let parts: Vec<f64> = value
                    .split(['x', '×', ','])
                    .filter_map(|part| part.trim().parse().ok())
                    .collect();
                if parts.len() == 2
                    && let Some(node) = self.state.read(cx).document.nodes().get(id)
                {
                    let mut transform = node.transform;
                    transform.size.width = pg_model::Fixed::from_f64(parts[0]);
                    transform.size.height = pg_model::Fixed::from_f64(parts[1]);
                    self.state.update(cx, |state, _| {
                        state.submit_payload(pg_model::ResolvedCommand::SetTransform {
                            id,
                            transform,
                        });
                    });
                }
            }
            EditTarget::Attribute(id, key) => self.state.update(cx, |state, _| {
                state.submit_payload(pg_model::ResolvedCommand::SetAttribute {
                    target: AttributeTarget::Node(id),
                    key,
                    value: AttrValue::Str(value),
                });
            }),
            EditTarget::Component(id, component, key, field_type) => {
                let attr_value = match field_type {
                    FieldType::Bool => {
                        AttrValue::Bool(value.eq_ignore_ascii_case("true") || value == "1")
                    }
                    FieldType::Int => AttrValue::Int(value.parse().unwrap_or(0)),
                    FieldType::Str | FieldType::AssetRef => AttrValue::Str(value),
                };
                let mut values = self
                    .state
                    .read(cx)
                    .document
                    .components()
                    .get(id, component)
                    .cloned()
                    .unwrap_or_default();
                values.insert(key.clone(), attr_value);
                self.state.update(cx, |state, _| {
                    state.submit_payload(pg_model::ResolvedCommand::SetComponent {
                        node: id,
                        component,
                        values,
                    });
                });
            }
        }
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }
}

impl BasePanel for InspectorPanel {
    fn panel_name(&self) -> &'static str {
        "inspector"
    }
}

impl Panel for InspectorPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Icon::new(gpui_kit::assets::IconName::SlidersHorizontal)
    }
}

impl EventEmitter<PanelEvent> for InspectorPanel {}

impl Focusable for InspectorPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for InspectorPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected: Vec<NodeId> = self.state.read(cx).selection.ids().collect();
        let schemas = self.state.read(cx).plugins.component_schemas();
        let this = cx.entity();

        let mut content = div()
            .id("inspector")
            .size_full()
            .overflow_scroll()
            .v_flex()
            .gap_2()
            .p_3()
            .child(
                div()
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "enter" {
                            this.commit(window, cx);
                        }
                    }))
                    .child(Input::new(&self.input)),
            );
        if selected.is_empty() {
            content = content.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("Nothing selected"),
            );
        }
        for id in selected {
            content = content.child(node_section(id, &this, &schemas, cx));
        }
        content.child(div().h(px(8.0)))
    }
}

fn node_section(
    id: NodeId,
    panel: &Entity<InspectorPanel>,
    schemas: &[pg_model::ComponentSchema],
    cx: &mut Context<InspectorPanel>,
) -> gpui_kit::AnyElement {
    let (node, name, ops) = {
        let state = panel.read(cx).state.read(cx);
        let node = state.document.nodes().get(id).cloned();
        let name = super::display_names(&state.document)
            .get(&id)
            .cloned()
            .unwrap_or_default();
        let ops = node
            .as_ref()
            .map(|node| state.plugins.operations_for(node.kind))
            .unwrap_or_default();
        (node, name, ops)
    };
    let Some(node) = node else {
        return div().into_any_element();
    };

    let mut rows = div().id(format!("inspector-{id}")).v_flex().gap_1().mb_2();
    rows = rows
        .child(edit_row(panel, "名称", name, EditTarget::Name(id), cx))
        .child(edit_row(
            panel,
            "X",
            format!("{:.0}", node.transform.position.x.to_f64()),
            EditTarget::Position(id),
            cx,
        ))
        .child(edit_row(
            panel,
            "尺寸",
            format!(
                "{} × {}",
                node.transform.size.width.to_f64().round() as i64,
                node.transform.size.height.to_f64().round() as i64
            ),
            EditTarget::Size(id),
            cx,
        ));

    for schema in schemas.iter().filter(|schema| schema.kind == node.kind) {
        let values = panel
            .read(cx)
            .state
            .read(cx)
            .document
            .components()
            .get(id, schema.id)
            .cloned()
            .unwrap_or_default();
        for field in &schema.fields {
            let value = values
                .get(&field.name)
                .map(|value| match value {
                    AttrValue::Bool(flag) => flag.to_string(),
                    AttrValue::Int(number) => number.to_string(),
                    AttrValue::Str(text) => text.clone(),
                })
                .unwrap_or_default();
            rows = rows.child(edit_row(
                panel,
                &field.name,
                value,
                EditTarget::Component(id, schema.id, field.name.clone(), field.field_type.clone()),
                cx,
            ));
        }
    }

    for (key, value) in node.attributes.iter() {
        let text = match value {
            AttrValue::Bool(flag) => flag.to_string(),
            AttrValue::Int(number) => number.to_string(),
            AttrValue::Str(text) => text.clone(),
        };
        rows = rows.child(edit_row(
            panel,
            key,
            text,
            EditTarget::Attribute(id, key.to_string()),
            cx,
        ));
    }

    let flags = node.flags;
    let state = panel.read(cx).state.clone();
    rows = rows.child(
        h_flex()
            .gap_2()
            .text_xs()
            .child(flag_button("隐藏", flags.contains(NodeFlags::HIDDEN), {
                let state = state.clone();
                move |_, _, cx: &mut App| {
                    state.update(cx, |state, _| {
                        state.submit_payload(pg_model::ResolvedCommand::SetNodeFlags {
                            id,
                            flags: NodeFlags::HIDDEN.bits(),
                            enabled: !flags.contains(NodeFlags::HIDDEN),
                        })
                    })
                }
            }))
            .child(flag_button("锁定", flags.contains(NodeFlags::LOCKED), {
                move |_, _, cx: &mut App| {
                    state.update(cx, |state, _| {
                        state.submit_payload(pg_model::ResolvedCommand::SetNodeFlags {
                            id,
                            flags: NodeFlags::LOCKED.bits(),
                            enabled: !flags.contains(NodeFlags::LOCKED),
                        })
                    })
                }
            })),
    );

    for op in ops {
        let state = panel.read(cx).state.clone();
        rows = rows.child(
            Button::new(format!("node-op-{}-{}", id, op.id))
                .ghost()
                .child(op.label.clone())
                .on_click(move |_: &ClickEvent, _, cx: &mut App| {
                    state.update(cx, |state, _| {
                        state.invoke_node_operation(id, &op.id, serde_json::json!({}))
                    });
                    cx.notify(state.entity_id());
                }),
        );
    }
    rows.into_any_element()
}

fn edit_row(
    panel: &Entity<InspectorPanel>,
    label: &str,
    value: String,
    target: EditTarget,
    cx: &mut Context<InspectorPanel>,
) -> impl IntoElement {
    let panel = panel.clone();
    let value_for_button = value.clone();
    let label_id = label.to_string();
    let muted = cx.theme().muted_foreground;
    h_flex()
        .justify_between()
        .text_sm()
        .gap_2()
        .child(div().text_color(muted).child(label.to_string()))
        .child(
            Button::new(format!("inspector-edit-{label_id}-{}", value.clone()))
                .ghost()
                .child(value_for_button)
                .on_click(move |_: &ClickEvent, window, cx: &mut App| {
                    let value = panel.read(cx).input.read(cx).value().to_string();
                    panel.update(cx, |panel, cx| {
                        panel.set_target(target.clone(), value.clone(), window, cx)
                    });
                }),
        )
}

fn flag_button(
    label: &'static str,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    Button::new(label)
        .ghost()
        .selected(active)
        .child(label)
        .on_click(on_click)
}

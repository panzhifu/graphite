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
use pg_model::{AttrValue, AttributeTarget, ComponentId, FieldType, NodeFlags, NodeId, SizeAdjust};

/// Which value the shared quick-edit input writes on Enter.
#[derive(Clone, Debug, PartialEq, Eq)]
enum EditTarget {
    Name(NodeId),
    EdgeLabel(pg_model::EdgeId),
    PortName(NodeId, String),
    PortType(NodeId, String),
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
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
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
            EditTarget::EdgeLabel(id) => self.state.update(cx, |state, ctx| {
                if state.wiring.selected == Some(id) {
                    state.submit_payload(pg_model::ResolvedCommand::SetAttribute {
                        target: AttributeTarget::Edge(id),
                        key: "label".into(),
                        value: AttrValue::Str(value),
                    });
                    ctx.notify();
                }
            }),
            EditTarget::PortName(id, ref key) | EditTarget::PortType(id, ref key) => {
                let rename = matches!(target, EditTarget::PortName(..));
                self.state.update(cx, |state, ctx| {
                    if !state.selection.contains(id) {
                        return;
                    }
                    let Some(node) = state.document.nodes().get(id) else {
                        return;
                    };
                    let mut ports = node.ports().to_vec();
                    if let Some(p) = ports.iter_mut().find(|p| p.id == *key) {
                        if rename {
                            p.label = value;
                        } else {
                            p.data_type = value.trim().into();
                        }
                        state.submit_payload(pg_model::ResolvedCommand::set_ports(id, ports));
                        ctx.notify();
                    }
                });
            }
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
                if let Some((width, height)) = value.split_once(['x', 'X', '×', ','])
                    && let (Ok(w), Ok(h)) =
                        (width.trim().parse::<f64>(), height.trim().parse::<f64>())
                    && w.is_finite()
                    && h.is_finite()
                    && w > 0.
                    && h > 0.
                {
                    self.state.update(cx, |s, ctx| {
                        s.inspector_resize(
                            id,
                            SizeAdjust::Manual,
                            Some(pg_model::Size2D::from_f64(w, h)),
                            window,
                        );
                        ctx.notify();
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                        cx.stop_propagation();
                        if event.keystroke.key == "enter" {
                            this.commit(window, cx);
                        }
                    }))
                    .child(Input::new(&self.input)),
            );
        if let Some(id) = self.state.read(cx).wiring.selected
            && selected.is_empty()
            && let Some(edge) = self.state.read(cx).document.edges().get(id).cloned()
        {
            let label = edge
                .attributes
                .get("label")
                .and_then(AttrValue::as_str)
                .unwrap_or_default();
            let style = edge
                .attributes
                .get(pg_interaction::wires::STYLE)
                .and_then(AttrValue::as_str)
                .unwrap_or("curve");
            content = content.child("连线").child(edit_row(
                &this,
                "标签",
                label.into(),
                EditTarget::EdgeLabel(id),
                cx,
            ));
            if let Some(pair) = edge.port_pair() {
                content = content.child(
                    div()
                        .text_sm()
                        .child(format!("{} → {}", pair.source, pair.target)),
                );
            }
            let mut buttons = h_flex().gap_1();
            for (key, title) in [
                ("curve", "曲线"),
                ("straight", "直线"),
                ("orthogonal", "折线"),
            ] {
                let state = self.state.clone();
                buttons = buttons.child(flag_button(title, style == key, move |_, _, cx| {
                    state.update(cx, |state, ctx| {
                        state.submit_payload(pg_model::ResolvedCommand::SetAttribute {
                            target: AttributeTarget::Edge(id),
                            key: pg_interaction::wires::STYLE.into(),
                            value: AttrValue::Str(key.into()),
                        });
                        ctx.notify();
                    })
                }));
            }
            content = content.child(buttons).child(
                div()
                    .text_xs()
                    .child("拖动端点重接 · Delete 删除 · Alt 拖动切线"),
            );
        } else if selected.is_empty() {
            content = content.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("Nothing selected"),
            );
        }
        for id in selected {
            content = content.child(node_section(id, &this, &schemas, window, cx));
        }
        content.child(div().h(px(8.0)))
    }
}

fn node_section(
    id: NodeId,
    panel: &Entity<InspectorPanel>,
    schemas: &[pg_model::ComponentSchema],
    window: &Window,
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

    let displayed = match node.size_adjust {
        SizeAdjust::Auto => crate::canvas_view::auto_size(
            &panel.read(cx).state.read(cx).document,
            id,
            &node,
            &mut |text| crate::canvas_view::measure_text(window, text),
        ),
        SizeAdjust::Manual => crate::node_ui::size_for(&node)
            .unwrap_or_else(|| crate::node_ui::manual_size(&node, node.transform.size)),
    };
    let mut modes = h_flex().gap_1();
    for (mode, label) in [
        (SizeAdjust::Auto, "自动尺寸"),
        (SizeAdjust::Manual, "手动尺寸"),
    ] {
        let state = panel.read(cx).state.clone();
        modes = modes.child(
            Button::new(format!("size-mode-{id}-{mode:?}"))
                .ghost()
                .selected(node.size_adjust == mode)
                .child(label)
                .on_click(move |_, window, cx| {
                    state.update(cx, |s, ctx| {
                        s.inspector_resize(id, mode, None, window);
                        ctx.notify();
                    })
                }),
        );
    }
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
                displayed.width.to_f64().round() as i64,
                displayed.height.to_f64().round() as i64
            ),
            EditTarget::Size(id),
            cx,
        ))
        .child(modes);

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
                    AttrValue::Ports(_) | AttrValue::PortPair(_) => String::new(),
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
        if crate::node_ui::panel(node.kind).is_some_and(|p| p.owns(key)) {
            continue;
        }
        let text = match value {
            AttrValue::Bool(flag) => flag.to_string(),
            AttrValue::Int(number) => number.to_string(),
            AttrValue::Str(text) => text.clone(),
            AttrValue::Ports(_) | AttrValue::PortPair(_) => continue,
        };
        rows = rows.child(edit_row(
            panel,
            key,
            text,
            EditTarget::Attribute(id, key.to_string()),
            cx,
        ));
    }

    rows = rows.child(port_section(panel, id, &node, cx));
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
    let value_for_button = if value.is_empty() {
        "点击编辑".into()
    } else {
        value.clone()
    };
    let label_id = label.to_string();
    let muted = cx.theme().muted_foreground;
    h_flex()
        .justify_between()
        .text_sm()
        .gap_2()
        .child(div().text_color(muted).child(label.to_string()))
        .child(
            Button::new(format!("inspector-edit-{label_id}-{target:?}"))
                .ghost()
                .child(value_for_button)
                .on_click(move |_: &ClickEvent, window, cx: &mut App| {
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

fn port_section(
    panel: &Entity<InspectorPanel>,
    id: NodeId,
    node: &pg_model::Node,
    cx: &mut Context<InspectorPanel>,
) -> impl IntoElement {
    use pg_model::{Port, PortDirection as D, ResolvedCommand};
    let mut rows = div().v_flex().gap_1().child("端口");
    for port in node.ports() {
        let title = if port.direction == D::Input {
            "输入"
        } else {
            "输出"
        };
        rows = rows
            .child(edit_row(
                panel,
                title,
                port.label.clone(),
                EditTarget::PortName(id, port.id.clone()),
                cx,
            ))
            .child(edit_row(
                panel,
                "类型",
                port.data_type.clone(),
                EditTarget::PortType(id, port.id.clone()),
                cx,
            ));
        let mut sides = h_flex().gap_1();
        for side in pg_model::PortSide::ALL {
            use pg_model::PortSide::*;
            let title = match side {
                Left => "左",
                Right => "右",
                Top => "上",
                Bottom => "下",
            };
            let key = port.id.clone();
            let state = panel.read(cx).state.clone();
            sides = sides.child(
                Button::new(format!("side-{id}-{key}-{title}"))
                    .ghost()
                    .selected(port.side == side)
                    .child(title)
                    .on_click(move |_, _, cx| {
                        state.update(cx, |state, ctx| {
                            let Some(node) = state.document.nodes().get(id) else {
                                return;
                            };
                            let mut ports = node.ports().to_vec();
                            let Some(p) = ports.iter_mut().find(|p| p.id == key) else {
                                return;
                            };
                            if p.side != side {
                                p.side = side;
                                state.submit_payload(ResolvedCommand::set_ports(id, ports));
                                ctx.notify();
                            }
                        });
                    }),
            );
        }
        rows = rows.child(sides);
        let mut actions = h_flex().gap_1();
        for (action, text) in [
            (
                "many",
                if port.multiple {
                    "多连接"
                } else {
                    "单连接"
                },
            ),
            ("remove", "移除"),
        ] {
            let state = panel.read(cx).state.clone();
            let key = port.id.clone();
            actions = actions.child(
                Button::new(format!("{id}-{action}-{key}"))
                    .ghost()
                    .child(text)
                    .on_click(move |_, _, cx| {
                        state.update(cx, |state, ctx| {
                            let Some(node) = state.document.nodes().get(id) else {
                                return;
                            };
                            let mut ports = node.ports().to_vec();
                            if action == "remove" {
                                ports.retain(|p| p.id != key);
                            } else if let Some(p) = ports.iter_mut().find(|p| p.id == key) {
                                p.multiple = !p.multiple;
                            }
                            state.submit_payload(ResolvedCommand::set_ports(id, ports));
                            ctx.notify();
                        })
                    }),
            );
        }
        rows = rows.child(actions);
    }
    let mut buttons = h_flex().gap_1();
    for (dir, title) in [(D::Input, "+ 输入"), (D::Output, "+ 输出")] {
        let state = panel.read(cx).state.clone();
        buttons = buttons.child(
            Button::new(format!("{id}-{title}"))
                .ghost()
                .child(title)
                .on_click(move |_, _, cx| {
                    state.update(cx, |state, ctx| {
                        let Some(node) = state.document.nodes().get(id) else {
                            return;
                        };
                        let mut ports = node.ports().to_vec();
                        let mut port = Port::new(pg_model::NodeId::new().to_string(), dir, "*");
                        port.label = format!(
                            "{} {}",
                            if dir == D::Input { "输入" } else { "输出" },
                            ports.iter().filter(|p| p.direction == dir).count() + 1
                        );
                        ports.push(port);
                        state.submit_payload(ResolvedCommand::set_ports(id, ports));
                        ctx.notify();
                    })
                }),
        );
    }
    rows.child(buttons)
}

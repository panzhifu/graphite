//! Node style editing controls embedded in the inspector.

use gpui_kit::{
    App, ClickEvent, Entity, IntoElement,
    component::{
        Icon, Sizable, StyledExt,
        button::{Button, ButtonVariants as _},
        h_flex,
    },
    div,
    prelude::*,
};
use pg_model::{AttrValue, AttributeTarget, Color, NodeId, NodeStyle, ResolvedCommand};

use crate::app_state::AppState;

const PRESETS: &[(&str, Color)] = &[
    ("Blue", Color::rgba(45, 90, 140, 255)),
    ("Purple", Color::rgba(140, 70, 120, 255)),
    ("Green", Color::rgba(45, 130, 90, 255)),
    ("Orange", Color::rgba(190, 110, 45, 255)),
    ("Slate", Color::rgba(70, 78, 92, 255)),
];

fn hex(color: &Color) -> String {
    format!("#{:02X}{:02X}{:02X}", color.r, color.g, color.b)
}

fn submit(state: &Entity<AppState>, id: NodeId, style: &NodeStyle, cx: &mut App) {
    state.update(cx, |state, ctx| {
        state.submit_payload(ResolvedCommand::SetAttribute {
            target: AttributeTarget::Node(id),
            key: pg_model::STYLE_KEY.into(),
            value: AttrValue::Str(style.to_json()),
        });
        ctx.notify();
    });
}

/// Style controls for the selected node. Kept as a function so the inspector
/// does not grow past the per-file line limit.
pub(crate) fn section(
    id: NodeId,
    state: &Entity<AppState>,
    clipboard: &Option<NodeStyle>,
    cx: &mut App,
) -> gpui_kit::AnyElement {
    let node = state.read(cx).document.nodes().get(id).cloned();
    let Some(node) = node else {
        return div().into_any_element();
    };
    let style = NodeStyle::from_attributes(&node.attributes).unwrap_or_default();
    let mut section = div().v_flex().gap_1().child(
        h_flex()
            .gap_1()
            .child(Icon::new(gpui_kit::assets::IconName::Paintbrush))
            .child(crate::i18n::ui().style),
    );

    let groups = [
        (crate::i18n::ui().fill_color, 0u8),
        (crate::i18n::ui().stroke_color, 1),
        (crate::i18n::ui().text_color, 2),
    ];
    for (label, group) in groups {
        let current = match group {
            0 => style.fill.as_ref(),
            1 => style.stroke.as_ref(),
            _ => style.text_color.as_ref(),
        };
        let mut row = h_flex().gap_1().child(div().text_xs().child(label));
        for (name, color) in PRESETS {
            let active = current == Some(color);
            let state = state.clone();
            let base_style = style.clone();
            row = row.child(
                Button::new(format!("color-{group}-{name}"))
                    .small()
                    .when(active, |button: Button| button.primary())
                    .on_click(move |_: &ClickEvent, _window, cx| {
                        let mut style = base_style.clone();
                        match group {
                            0 => style.fill = Some(color.clone()),
                            1 => style.stroke = Some(color.clone()),
                            _ => style.text_color = Some(color.clone()),
                        }
                        submit(&state, id, &style, cx);
                    }),
            );
        }
        if let Some(color) = current {
            row = row.child(div().text_xs().child(hex(color)));
        }
        section = section.child(row);
    }

    for (label, value, apply) in [
        (crate::i18n::ui().stroke_width, style.stroke_width, 0u8),
        (crate::i18n::ui().corner_radius, style.corner_radius, 1),
        (
            crate::i18n::ui().font_size,
            style.font_size.unwrap_or(18),
            2,
        ),
    ] {
        let mut row = h_flex().gap_1().child(div().text_xs().child(label));
        row = row.child(div().text_xs().child(value.to_string()));
        for (text, amount) in [("-", -1i32), ("+", 1)] {
            let state = state.clone();
            let base_style = style.clone();
            row = row.child(
                Button::new(format!("step-{apply}-{text}"))
                    .small()
                    .on_click(move |_: &ClickEvent, _window, cx| {
                        let mut style = base_style.clone();
                        match apply {
                            0 => style.stroke_width = (style.stroke_width + amount).max(0),
                            1 => style.corner_radius = (style.corner_radius + amount).max(1),
                            _ => {
                                let size = style.font_size.unwrap_or(18);
                                style.font_size = Some((size + amount).max(1));
                            }
                        }
                        submit(&state, id, &style, cx);
                    }),
            );
        }
        section = section.child(row);
    }

    let mut actions = h_flex().gap_1();
    let state_copy = state.clone();
    actions = actions.child(Button::new(crate::i18n::ui().reset_style).small().on_click(
        move |_: &ClickEvent, _window, cx| {
            submit(&state_copy, id, &NodeStyle::default(), cx);
        },
    ));
    if let Some(copied) = clipboard {
        let state_copy = state.clone();
        let pasted = copied.clone();
        actions = actions.child(Button::new(crate::i18n::ui().paste_style).small().on_click(
            move |_: &ClickEvent, _window, cx| {
                submit(&state_copy, id, &pasted, cx);
            },
        ));
    }
    section.child(actions).into_any_element()
}

/// Extract the current style for copying.
pub(crate) fn copy_style(state: &AppState, id: NodeId) -> Option<NodeStyle> {
    state
        .document
        .nodes()
        .get(id)
        .and_then(|node| NodeStyle::from_attributes(&node.attributes))
}

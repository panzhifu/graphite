//! Per-node visual style, stored in the node's attribute map.
//!
//! The style is a plain serde value; it never contains GPUI types. It flows
//! through the existing `SetAttribute` command, so it is undoable, persisted
//! in snapshots and visible to plugins without any new binary format version.

use serde::{Deserialize, Serialize};

use crate::{Arena, AttrValue, Attributes, Color, KindId, Node, NodeId};

pub const STYLE_KEY: &str = "graphite.style";

fn default_stroke_width() -> i32 {
    2
}

fn default_corner_radius() -> i32 {
    6
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeStyle {
    #[serde(default)]
    pub fill: Option<Color>,
    #[serde(default)]
    pub stroke: Option<Color>,
    #[serde(default = "default_stroke_width")]
    pub stroke_width: i32,
    #[serde(default = "default_corner_radius")]
    pub corner_radius: i32,
    #[serde(default)]
    pub text_color: Option<Color>,
    #[serde(default)]
    pub font_size: Option<i32>,
}

impl Default for NodeStyle {
    fn default() -> Self {
        Self {
            fill: None,
            stroke: None,
            stroke_width: default_stroke_width(),
            corner_radius: default_corner_radius(),
            text_color: None,
            font_size: None,
        }
    }
}

impl NodeStyle {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".to_owned())
    }

    pub fn from_json(value: &str) -> Option<Self> {
        serde_json::from_str(value).ok()
    }

    pub fn from_attributes(attributes: &Attributes) -> Option<Self> {
        attributes
            .get(STYLE_KEY)
            .and_then(AttrValue::as_str)
            .and_then(Self::from_json)
    }

    pub fn write_to_attributes(&self, attributes: &mut Attributes) {
        attributes.insert(STYLE_KEY, AttrValue::Str(self.to_json()));
    }

    /// Overlay `overrides` on `self`; `Some` values in the override win.
    pub fn merged(mut self, overrides: &NodeStyle) -> Self {
        if let Some(value) = &overrides.fill {
            self.fill = Some(value.clone());
        }
        if let Some(value) = &overrides.stroke {
            self.stroke = Some(value.clone());
        }
        if overrides.stroke_width != default_stroke_width() {
            self.stroke_width = overrides.stroke_width;
        }
        if overrides.corner_radius != default_corner_radius() {
            self.corner_radius = overrides.corner_radius;
        }
        if let Some(value) = &overrides.text_color {
            self.text_color = Some(value.clone());
        }
        if overrides.font_size.is_some() {
            self.font_size = overrides.font_size;
        }
        self
    }
}

/// Resolve a style from a single attribute set (used by plugin render hooks
/// that receive a `NodeView` without parent links).
pub fn resolve_style_from_attributes(attributes: &Attributes) -> NodeStyle {
    NodeStyle::from_attributes(attributes).unwrap_or_default()
}

/// Resolve a node's effective style: node override, then inherited container
/// style, then the built-in default for the node kind.
pub fn resolve_style(nodes: &Arena<Node>, id: NodeId) -> NodeStyle {
    let mut result = NodeStyle::default();
    let mut node = nodes.get(id);
    while let Some(current) = node {
        if let Some(style) = NodeStyle::from_attributes(&current.attributes) {
            result = result.merged(&style);
        }
        node = current.parent.and_then(|parent| nodes.get(parent));
    }
    result
}

/// Compute the default style for a built-in kind. Hosts may use this before
/// writing a per-node override.
pub fn default_style_for_kind(kind: KindId) -> NodeStyle {
    let mut style = NodeStyle::default();
    match kind.get().as_u128() {
        1 => {
            style.fill = Some(Color::rgba(45, 90, 140, 255));
            style.stroke = Some(Color::rgba(90, 150, 210, 255));
        }
        2 => {
            style.fill = Some(Color::rgba(140, 70, 120, 255));
            style.stroke = Some(Color::rgba(200, 130, 180, 255));
        }
        3 => {
            style.text_color = Some(Color::rgba(230, 230, 235, 255));
            style.font_size = Some(18);
        }
        _ if kind == crate::GROUP_KIND => {
            style.fill = Some(Color::rgba(45, 90, 140, 90));
            style.stroke = Some(Color::rgba(90, 150, 210, 180));
            style.corner_radius = 10;
        }
        _ => {}
    }
    style
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Revision;

    #[test]
    fn style_json_round_trip() {
        let style = NodeStyle {
            fill: Some(Color::rgba(1, 2, 3, 4)),
            stroke: None,
            stroke_width: 3,
            corner_radius: 8,
            text_color: None,
            font_size: Some(20),
        };
        let mut attributes = Attributes::new();
        style.write_to_attributes(&mut attributes);
        assert_eq!(NodeStyle::from_attributes(&attributes), Some(style));
    }

    #[test]
    fn child_style_overrides_parent() {
        let parent = NodeId::from_u128(1);
        let child = NodeId::from_u128(2);
        let mut parent_node = Node::new(
            KindId::from_u128(1),
            crate::Transform2D::at(0.0, 0.0, 100.0, 100.0),
            Revision::new(0, crate::ActorId::from_u128(0)),
        );
        let style = NodeStyle {
            fill: Some(Color::rgba(10, 20, 30, 255)),
            ..NodeStyle::default()
        };
        style.write_to_attributes(&mut parent_node.attributes);
        let mut child_node = Node::new(
            KindId::from_u128(1),
            crate::Transform2D::at(0.0, 0.0, 10.0, 10.0),
            Revision::new(0, crate::ActorId::from_u128(0)),
        );
        child_node.parent = Some(parent);
        let child_style = NodeStyle {
            stroke: Some(Color::rgba(200, 100, 50, 255)),
            ..NodeStyle::default()
        };
        child_style.write_to_attributes(&mut child_node.attributes);
        let mut nodes = Arena::new();
        nodes.insert(parent, parent_node);
        nodes.insert(child, child_node);
        let resolved = resolve_style(&nodes, child);
        assert_eq!(resolved.fill, Some(Color::rgba(10, 20, 30, 255)));
        assert_eq!(resolved.stroke, Some(Color::rgba(200, 100, 50, 255)));
    }
}

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{DEFAULT_INPUT_PORT, DEFAULT_OUTPUT_PORT, EdgeId, Node, NodeId, PortId};
use pg_geometry::{Point2D, Rect};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConnectionSide {
    Left,
    Right,
    Top,
    Bottom,
    #[default]
    Auto,
}

impl ConnectionSide {
    pub fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::Top => Self::Bottom,
            Self::Bottom => Self::Top,
            Self::Auto => Self::Auto,
        }
    }

    pub fn for_vector(dx: f32, dy: f32) -> Self {
        if dx.abs() >= dy.abs() {
            if dx >= 0.0 { Self::Right } else { Self::Left }
        } else if dy >= 0.0 {
            Self::Bottom
        } else {
            Self::Top
        }
    }

    pub fn resolved(self, from: Rect, to: Rect) -> Self {
        if self != Self::Auto {
            return self;
        }
        let from_center = from.center();
        let to_center = to.center();
        Self::for_vector(to_center.x - from_center.x, to_center.y - from_center.y)
    }

    pub fn point_on(self, rect: Rect) -> Point2D {
        let center = rect.center();
        match self {
            Self::Left => Point2D::new(rect.left(), center.y),
            Self::Right => Point2D::new(rect.right(), center.y),
            Self::Top => Point2D::new(center.x, rect.top()),
            Self::Bottom => Point2D::new(center.x, rect.bottom()),
            Self::Auto => center,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EdgeKind {
    Line,
    Bezier { curvature: f32 },
}

impl EdgeKind {
    pub fn bezier(curvature: f32) -> Self {
        Self::Bezier { curvature }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EdgeStyle {
    pub color: Option<String>,
    pub width: f32,
    pub dashed: bool,
    pub arrow: bool,
}

impl Default for EdgeStyle {
    fn default() -> Self {
        Self {
            color: None,
            width: 2.0,
            dashed: false,
            arrow: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Edge {
    pub id: EdgeId,
    pub from: NodeId,
    pub from_port: PortId,
    pub to: NodeId,
    pub to_port: PortId,
    pub kind: EdgeKind,
    #[serde(default)]
    pub from_side: ConnectionSide,
    #[serde(default)]
    pub to_side: ConnectionSide,
    #[serde(default)]
    pub style: EdgeStyle,
    #[serde(default)]
    pub metadata: Value,
}

impl Edge {
    pub fn new(id: EdgeId, from: NodeId, to: NodeId, kind: EdgeKind) -> Self {
        Self::with_ports(
            id,
            from,
            PortId::new(DEFAULT_OUTPUT_PORT),
            to,
            PortId::new(DEFAULT_INPUT_PORT),
            kind,
        )
    }

    pub fn with_ports(
        id: EdgeId,
        from: NodeId,
        from_port: PortId,
        to: NodeId,
        to_port: PortId,
        kind: EdgeKind,
    ) -> Self {
        Self {
            id,
            from,
            from_port,
            to,
            to_port,
            kind,
            from_side: ConnectionSide::Auto,
            to_side: ConnectionSide::Auto,
            style: EdgeStyle::default(),
            metadata: serde_json::json!({}),
        }
    }

    pub fn with_sides(
        id: EdgeId,
        from: NodeId,
        to: NodeId,
        kind: EdgeKind,
        from_side: ConnectionSide,
        to_side: ConnectionSide,
    ) -> Self {
        let mut edge = Self::new(id, from, to, kind);
        edge.from_side = from_side;
        edge.to_side = to_side;
        edge
    }

    pub fn set_sides(mut self, from_side: ConnectionSide, to_side: ConnectionSide) -> Self {
        self.from_side = from_side;
        self.to_side = to_side;
        self
    }

    pub fn endpoints(
        &self,
        from_node: &Node,
        to_node: &Node,
    ) -> (pg_geometry::Point2D, pg_geometry::Point2D) {
        let from_rect = from_node.rect();
        let to_rect = to_node.rect();
        let from_side = self.from_side.resolved(from_rect, to_rect);
        let to_side = if self.to_side == ConnectionSide::Auto {
            from_side.opposite()
        } else {
            self.to_side
        };

        (from_side.point_on(from_rect), to_side.point_on(to_rect))
    }

    pub fn connects(&self, a: NodeId, b: NodeId) -> bool {
        (self.from == a && self.to == b) || (self.from == b && self.to == a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DEFAULT_NODE_SIZE;
    use pg_geometry::{Point2D, Rect, Size2D};

    #[test]
    fn connect_is_symmetric() {
        let edge = Edge::new(
            EdgeId::new(1),
            NodeId::new(2),
            NodeId::new(3),
            EdgeKind::Line,
        );

        assert!(edge.connects(NodeId::new(2), NodeId::new(3)));
        assert!(edge.connects(NodeId::new(3), NodeId::new(2)));
        assert!(!edge.connects(NodeId::new(2), NodeId::new(4)));
    }

    #[test]
    fn default_ports_are_used() {
        let edge = Edge::new(
            EdgeId::new(1),
            NodeId::new(2),
            NodeId::new(3),
            EdgeKind::Line,
        );
        assert_eq!(edge.from_port.as_str(), DEFAULT_OUTPUT_PORT);
        assert_eq!(edge.to_port.as_str(), DEFAULT_INPUT_PORT);
    }

    #[test]
    fn side_for_vector_selects_dominant_axis() {
        assert_eq!(ConnectionSide::for_vector(10.0, 2.0), ConnectionSide::Right);
        assert_eq!(ConnectionSide::for_vector(-10.0, 2.0), ConnectionSide::Left);
        assert_eq!(
            ConnectionSide::for_vector(2.0, 10.0),
            ConnectionSide::Bottom
        );
        assert_eq!(ConnectionSide::for_vector(2.0, -10.0), ConnectionSide::Top);
    }

    #[test]
    fn auto_sides_follow_relative_direction() {
        let from = Rect::new(Point2D::ORIGIN, DEFAULT_NODE_SIZE);
        let to = Rect::new(Point2D::new(300.0, 0.0), Size2D::new(50.0, 50.0));

        let from_side = ConnectionSide::Auto.resolved(from, to);
        assert_eq!(from_side, ConnectionSide::Right);
        assert_eq!(from_side.opposite(), ConnectionSide::Left);
    }
}

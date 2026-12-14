use super::{Number, Panel, Row};
use crate::app_state::AppState;
use pg_model::{
    AttributeTarget, KindId, Node, NodeId, Point2D, Rect, ResolvedCommand as Cmd, Transform2D,
};

pub(crate) const STORYBOARD: u128 = 5;
pub(super) const SHOT: &str = "shot.framing";
pub(super) const DESCRIPTION: &str = "shot.description";
pub(super) const CHECKED: &str = "shot.approved";

pub(super) const PANEL: Panel = Panel {
    title: "分镜卡",
    width: 288.,
    rows: &[
        Row::Preview {
            inputs: &["in", "in_top"],
            height: 144.,
            framing,
        },
        Row::Text {
            key: DESCRIPTION,
            placeholder: "输入镜头描述…",
            lines: 3,
        },
        Row::Choice {
            key: SHOT,
            label: "景别",
            items: &["远景", "全景", "中景", "近景", "特写"],
        },
        Row::number(Number {
            key: "shot.number",
            label: "镜号",
            min: 1,
            max: 9999,
            step: 1,
            default: 1,
            decimals: 0,
            slider: false,
        }),
        Row::number(Number {
            key: "shot.duration_ds",
            label: "时长（秒）",
            min: 1,
            max: 300,
            step: 1,
            default: 30,
            decimals: 1,
            slider: true,
        }),
        Row::Group {
            gap: 8.,
            children: &[
                Row::Toggle {
                    key: CHECKED,
                    label: "已确认",
                },
                Row::Button {
                    label: "重置卡片",
                    action: reset,
                },
            ],
        },
    ],
};

fn framing(node: &Node) -> f64 {
    match super::string(node, SHOT).unwrap_or("远景") {
        "全景" => 0.075,
        "中景" => 0.14,
        "近景" => 0.23,
        "特写" => 0.41,
        _ => 0.042,
    }
}

fn reset(id: NodeId, node: &Node) -> Vec<Cmd> {
    fn keys<'a>(rows: &'a [Row], out: &mut Vec<&'a str>) {
        for row in rows {
            match row {
                Row::Group { children, .. } => keys(children, out),
                row => out.extend(row.key()),
            }
        }
    }
    let mut owned = vec![];
    keys(PANEL.rows, &mut owned);
    let mut commands = vec![];
    for key in owned.into_iter().chain(["asset_hash", "mime"]) {
        if node.attributes.get(key).is_some() {
            commands.push(Cmd::RemoveAttribute {
                target: AttributeTarget::Node(id),
                key: key.into(),
            });
        }
    }
    commands
}

/// Toolbar creation has no canvas pointer, so find a free spot in the viewport.
pub(crate) fn create_storyboard(state: &mut AppState) {
    let size = PANEL.size(false);
    let half = pg_model::Vector2D::from_f64(size.width.to_f64() / 2., size.height.to_f64() / 2.);
    let mut origin = state.camera.center - half;
    while let Some(right) = state
        .document
        .spatial()
        .query_rect(Rect::new(origin, size))
        .into_iter()
        .filter_map(|id| {
            state
                .document
                .spatial()
                .bounds_of(id)
                .map(|b| b.rect.max().x)
        })
        .max()
    {
        let next = right + pg_model::Fixed::from_f64(32.);
        if next <= origin.x {
            break;
        }
        origin.x = next;
    }
    let center = origin + half;
    place_card(state, center);
    if origin.x.to_f64() + size.width.to_f64()
        > state.camera.center.x.to_f64()
            + state.viewport.0 as f64 / state.camera.scale.to_f64() / 2.
    {
        state.camera.center = center;
    }
}

pub(crate) fn storyboard_at_pointer(state: &mut AppState, x: f32, y: f32) {
    let local = state.canvas_point(x, y);
    let viewport = Rect::new(
        Point2D::ORIGIN,
        pg_model::Size2D::from_f64(state.viewport.0 as f64, state.viewport.1 as f64),
    );
    if viewport.contains(local) {
        place_card(state, state.screen_to_world(x, y));
    } else {
        create_storyboard(state);
    }
}

fn place_card(state: &mut AppState, center: Point2D) {
    state.set_tool(pg_interaction::ToolKind::Select);
    let size = PANEL.size(false);
    let (w, h) = (size.width.to_f64(), size.height.to_f64());
    let id = state.create_node(
        KindId::from_u128(STORYBOARD),
        Transform2D::at(center.x.to_f64() - w / 2., center.y.to_f64() - h / 2., w, h),
        None,
    );
    if state.document.nodes().contains(id) {
        state.selection.select(id);
    }
}

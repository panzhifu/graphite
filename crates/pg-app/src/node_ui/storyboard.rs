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
        Row::Toggle {
            key: CHECKED,
            label: "已确认",
        },
        Row::Button {
            label: "重置卡片",
            action: reset,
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
    PANEL
        .rows
        .iter()
        .filter_map(|row| row.key())
        .chain(["asset_hash", "mime"])
        .filter(|key| node.attributes.get(key).is_some())
        .map(|key| Cmd::RemoveAttribute {
            target: AttributeTarget::Node(id),
            key: key.into(),
        })
        .collect()
}

pub(crate) fn create_storyboard(state: &mut AppState) {
    state.set_tool(pg_interaction::ToolKind::Select);
    let size = PANEL.size(false);
    let w = size.width.to_f64();
    let h = size.height.to_f64();
    let center = state.camera.center;
    let mut origin = Point2D::from_f64(center.x.to_f64() - w / 2., center.y.to_f64() - h / 2.);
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
    let id = state.create_node(
        KindId::from_u128(STORYBOARD),
        Transform2D::at(origin.x.to_f64(), origin.y.to_f64(), w, h),
        None,
    );
    if state.document.nodes().contains(id) {
        state.selection.select(id);
        let visible_width = state.viewport.0 as f64 / state.camera.scale.to_f64();
        if origin.x.to_f64() + w > center.x.to_f64() + visible_width / 2. {
            state.camera.center = Rect::new(origin, size).center();
        }
    }
}

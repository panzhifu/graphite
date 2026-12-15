//! Canvas-local right-click menu: node actions and quick creation.
//!
//! The menu is painted inside the canvas element instead of using GPUI's
//! `ContextMenuExt`, whose right-click handler opens immediately and would
//! conflict with the existing right-drag wire slicing gesture.

use gpui_kit::{App, Bounds, Pixels, Window, component::ActiveTheme, fill, point, px, size};
use pg_model::KindId;

/// Screen-pixel size of one menu row.
const ROW_H: f32 = 28.;
const MENU_W: f32 = 188.;
const PAD: f32 = 4.;

/// Screen-pixel travel above which a right press becomes a wire-cut drag.
pub(crate) const SLICE_THRESHOLD_PX: f32 = 5.;

/// Whether a right-button press has travelled far enough to start slicing.
pub(crate) fn crossed_slice_threshold(
    press: (f32, f32),
    origin: (f32, f32),
    current: (f32, f32),
) -> bool {
    let dx = current.0 - (press.0 + origin.0);
    let dy = current.1 - (press.1 + origin.1);
    (dx * dx + dy * dy).sqrt() >= SLICE_THRESHOLD_PX
}

#[derive(Clone, Copy)]
pub(crate) struct Press {
    /// Canvas-local screen position where the press began.
    pub at: (f32, f32),
    pub world: pg_model::Point2D,
    pub node: Option<pg_model::NodeId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    /// Quick-create a registered kind at the remembered world position.
    Create(u128),
    Duplicate,
    Delete,
    Inspect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Item {
    pub action: Action,
}

#[derive(Clone, Copy)]
pub(crate) struct State {
    /// Canvas-local screen position of the menu's top-left corner.
    pub at: (f32, f32),
    /// World position remembered for quick creation.
    pub world: pg_model::Point2D,
    /// Target node for node actions, if the right-click hit a node.
    pub node: Option<pg_model::NodeId>,
    pub items: &'static [Item],
    width: f32,
    row_height: f32,
}

impl State {
    pub fn new(at: (f32, f32), world: pg_model::Point2D, node: Option<pg_model::NodeId>) -> Self {
        Self {
            at,
            world,
            node,
            width: MENU_W,
            row_height: ROW_H,
            items: if node.is_some() {
                NODE_ITEMS
            } else {
                &BLANK_ITEMS
            },
        }
    }

    pub fn fit(mut self, viewport: (f32, f32)) -> Self {
        let (width, height) = viewport;
        let top = if height >= 320. { 42. } else { 0. };
        let bottom = if height >= 320. { 30. } else { 0. };
        self.width = MENU_W.min(width.max(1.));
        self.row_height =
            ROW_H.min(((height - top - bottom - 2. * PAD) / self.items.len() as f32).max(1.));
        self.at.0 = self.at.0.clamp(0., (width - self.width).max(0.));
        self.at.1 = self
            .at
            .1
            .clamp(top, (height - bottom - self.height()).max(top));
        if self.at.0 + self.width > width - 192. && self.at.1 + self.height() > height - 166. {
            if width >= self.width + 192. {
                self.at.0 = width - self.width - 192.;
            } else if height >= self.height() + 166. + top {
                self.at.1 = height - self.height() - 166.;
            }
        }
        self
    }

    pub fn height(&self) -> f32 {
        self.items.len() as f32 * self.row_height + PAD * 2.
    }

    /// Item under a canvas-local point, if any.
    pub fn hit(&self, x: f32, y: f32) -> Option<Item> {
        let top = self.at.1 + PAD;
        if x < self.at.0 || x > self.at.0 + self.width || y < top {
            return None;
        }
        let index = ((y - top) / self.row_height) as usize;
        self.items.get(index).copied()
    }
}

const NODE_ITEMS: &[Item] = &[
    Item {
        action: Action::Duplicate,
    },
    Item {
        action: Action::Delete,
    },
    Item {
        action: Action::Inspect,
    },
];
static BLANK_ITEMS: std::sync::LazyLock<Vec<Item>> = std::sync::LazyLock::new(|| {
    crate::node_registry::NodeKindRegistry::creatable()
        .map(|entry| Item {
            action: Action::Create(entry.id),
        })
        .collect()
});

/// Localized label of a menu item.
pub(crate) fn label(item: Item) -> String {
    let ui = crate::i18n::ui();
    match item.action {
        Action::Create(id) => {
            crate::node_registry::NodeKindRegistry::kind_name(KindId::from_u128(id)).to_owned()
        }
        Action::Duplicate => ui.duplicate_node.to_owned(),
        Action::Delete => ui.delete.to_owned(),
        Action::Inspect => ui.inspect_node.to_owned(),
    }
}

/// Apply a menu action to shared app state. All writes go through the same
/// command path as other edits, so quick-create and node actions are undoable.
pub(crate) fn activate(
    state: &mut crate::app_state::AppState,
    menu: State,
    item: Item,
    window: &Window,
) {
    match item.action {
        Action::Create(id) => {
            let kind = KindId::from_u128(id);
            let node = state.create_kind_at_window(kind, menu.world, window);
            if state.document.nodes().contains(node) {
                state.selection.select(node);
            }
        }
        Action::Duplicate => {
            if let Some(node) = menu.node {
                let payload = {
                    state.selection.select(node);
                    state.copy_selection()
                };
                if let Some(payload) = payload {
                    let _ = state.paste_payload(&payload);
                }
            }
        }
        Action::Delete => {
            if let Some(node) = menu.node {
                state.selection.select(node);
                let ids: Vec<_> = state.selection.ids().collect();
                let commands = pg_model::delete_commands(
                    &state.document,
                    &ids,
                    state.actor,
                    pg_model::TransactionId::new(),
                );
                if !commands.is_empty() {
                    state.commit_commands(commands);
                    state.selection.clear();
                }
            }
        }
        Action::Inspect => {
            if let Some(node) = menu.node {
                state.selection.select(node);
            }
        }
    }
}

pub(crate) fn paint(
    menu: &State,
    bounds: Bounds<Pixels>,
    hovered: Option<Item>,
    window: &mut Window,
    cx: &mut App,
) {
    let theme = &cx.theme().colors;
    let bg = theme.background;
    let border = theme.border;
    let ink = theme.foreground;
    let accent = theme.accent;
    let w = px(menu.width);
    let h = px(menu.height());
    let origin = point(
        bounds.origin.x + px(menu.at.0),
        bounds.origin.y + px(menu.at.1),
    );
    let panel = Bounds::new(origin, size(w, h));
    window.paint_quad(
        fill(panel, bg)
            .border_widths(px(1.))
            .border_color(border)
            .corner_radii(px(6.)),
    );
    for (i, item) in menu.items.iter().enumerate() {
        let row = Bounds::new(
            point(
                origin.x + px(PAD),
                origin.y + px(PAD + i as f32 * menu.row_height),
            ),
            size(w - px(PAD * 2.), px(menu.row_height)),
        );
        if hovered == Some(*item) {
            window.paint_quad(fill(row, accent.alpha(0.22)).corner_radii(px(4.)));
        }
        crate::canvas_view::label(
            &label(*item),
            point(row.origin.x + px(8.), row.origin.y + px(5.)),
            ink,
            window,
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_menu_lists_all_creatable_kinds() {
        let menu = State::new((10., 20.), pg_model::Point2D::ORIGIN, None);
        assert_eq!(menu.items.len(), 7);
        let creates: Vec<_> = menu
            .items
            .iter()
            .filter_map(|item| match item.action {
                Action::Create(id) => Some(id),
                _ => None,
            })
            .collect();
        assert_eq!(
            creates,
            [
                crate::node_registry::RECT,
                crate::node_registry::ELLIPSE,
                crate::node_registry::TEXT,
                crate::node_registry::IMAGE,
                crate::node_registry::NOTE,
                crate::node_registry::MEDIA_VIDEO,
                crate::node_registry::MEDIA_AUDIO,
            ]
        );
    }

    #[test]
    fn hit_test_maps_rows_and_ignores_gaps() {
        let menu = State::new(
            (10., 20.),
            pg_model::Point2D::ORIGIN,
            Some(pg_model::NodeId::from_u128(1)),
        );
        assert_eq!(menu.items.len(), 3);
        assert_eq!(menu.hit(20., 26.), Some(menu.items[0]));
        assert_eq!(menu.hit(20., 54.), Some(menu.items[1]));
        assert!(menu.hit(20., 20.).is_none());
        assert!(menu.hit(200., 26.).is_none());
        assert!(menu.hit(20., 110.).is_none());
    }

    #[test]
    fn node_menu_has_no_creation_items() {
        let menu = State::new(
            (0., 0.),
            pg_model::Point2D::ORIGIN,
            Some(pg_model::NodeId::from_u128(1)),
        );
        assert!(
            menu.items
                .iter()
                .all(|item| !matches!(item.action, Action::Create(_)))
        );
    }

    #[test]
    fn quick_create_uses_registry_size_and_is_undoable() {
        use crate::app_state::tests::test_state;
        let mut state = test_state();
        let center = pg_model::Point2D::from_f64(123., 456.);
        let before = state.document.nodes().len();
        let id = state.create_kind_at(
            pg_model::KindId::from_u128(crate::node_registry::RECT),
            center,
        );
        assert_eq!(state.document.nodes().len(), before + 1);
        let node = state.document.nodes().get(id).unwrap();
        assert_eq!(
            node.kind,
            pg_model::KindId::from_u128(crate::node_registry::RECT)
        );
        let expected = crate::node_registry::NodeKindRegistry::default_size(node.kind);
        assert_eq!(node.transform.size, expected);
        let actual_center = node.transform.position
            + pg_model::Vector2D::from_f64(
                node.transform.size.width.to_f64() / 2.,
                node.transform.size.height.to_f64() / 2.,
            );
        assert_eq!(actual_center, center);
        assert!(state.undo());
        assert_eq!(state.document.nodes().len(), before);
    }

    #[test]
    fn right_click_stays_a_click_until_the_slice_threshold() {
        let press = (100., 200.);
        let origin = (30., 40.);
        assert!(!crossed_slice_threshold(press, origin, (133., 243.)));
        assert!(crossed_slice_threshold(press, origin, (136., 244.)));
    }

    #[test]
    fn menu_flips_at_the_border_without_moving_creation_point() {
        for (w, h) in [(800., 600.), (220., 206.)] {
            let world = pg_model::Point2D::from_f64(120., 42.);
            let menu = State::new((w - 1., h - 1.), world, None).fit((w, h));
            assert!(menu.at.0 + menu.width <= w && menu.at.1 + menu.height() <= h);
            assert_eq!(menu.world, world);
            assert_eq!(
                menu.hit(menu.at.0 + 5., menu.at.1 + menu.height() - PAD - 1.),
                menu.items.last().copied()
            );
        }
    }
}

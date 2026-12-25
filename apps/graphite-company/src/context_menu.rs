//! Canvas-local right-click menu: node actions and quick creation.
//!
//! The menu is painted inside the canvas element instead of using GPUI's
//! `ContextMenuExt`, whose right-click handler opens immediately and would
//! conflict with the existing right-drag wire slicing gesture.

use crate::mindmap;
use gpui_kit::{App, Bounds, Pixels, Window, component::ActiveTheme, fill, point, px, size};
use graphite_notes::BlockKind;
use pg_model::{Document, KindId, NodeId, PluginRegistry, ResolvedCommand};
use std::borrow::Cow;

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
    /// Add code text or insert an image / video / audio block into a composite note.
    InsertBlock(BlockKind),
    Duplicate,
    Delete,
    Inspect,
    SetBranchCollapsed(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Item {
    pub action: Action,
}

#[derive(Clone)]
pub(crate) struct State {
    /// Canvas-local screen position of the menu's top-left corner.
    pub at: (f32, f32),
    /// World position remembered for quick creation.
    pub world: pg_model::Point2D,
    /// Target node for node actions, if the right-click hit a node.
    pub node: Option<pg_model::NodeId>,
    pub items: Cow<'static, [Item]>,
    width: f32,
    row_height: f32,
}

impl State {
    /// Pick the item list for the targeted node: branch folding, composite
    /// media inserts, or the plain node actions.
    pub fn with_node_actions(mut self, document: &Document) -> Self {
        let composite = self.node.is_some_and(|id| {
            document
                .nodes()
                .get(id)
                .is_some_and(crate::node_ui::is_composite)
        });
        if let Some(items) = match self
            .node
            .and_then(|id| mindmap::branch_collapsed(document, id))
        {
            Some(false) if composite => Some(COMPOSITE_EXPAND_ITEMS),
            Some(true) if composite => Some(COMPOSITE_COLLAPSE_ITEMS),
            Some(false) => Some(COLLAPSE_ITEMS),
            Some(true) => Some(EXPAND_ITEMS),
            None if composite => Some(COMPOSITE_ITEMS),
            None => None,
        } {
            self.items = Cow::Borrowed(items);
        }
        self
    }

    /// Rebuild the blank-canvas quick-create list from live plugin metadata.
    pub fn with_plugins(mut self, plugins: &PluginRegistry) -> Self {
        if self.node.is_none() {
            self.items = Cow::Owned(
                crate::node_registry::NodeKindRegistry::creatable_with(plugins)
                    .into_iter()
                    .map(|entry| Item {
                        action: Action::Create(entry.id()),
                    })
                    .collect(),
            );
        }
        self
    }

    pub fn new(at: (f32, f32), world: pg_model::Point2D, node: Option<pg_model::NodeId>) -> Self {
        Self {
            at,
            world,
            node,
            width: MENU_W,
            row_height: ROW_H,
            items: if node.is_some() {
                Cow::Borrowed(NODE_ITEMS)
            } else {
                Cow::Borrowed(BLANK_ITEMS.as_slice())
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

const NODE_ITEMS: &[Item; 3] = &[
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
const fn branch_items(collapsed: bool) -> [Item; 4] {
    [
        Item {
            action: Action::SetBranchCollapsed(collapsed),
        },
        NODE_ITEMS[0],
        NODE_ITEMS[1],
        NODE_ITEMS[2],
    ]
}
const COLLAPSE_ITEMS: &[Item] = &branch_items(true);
const EXPAND_ITEMS: &[Item] = &branch_items(false);

const INSERT_ITEMS: [Item; 4] = [
    Item {
        action: Action::InsertBlock(BlockKind::Code),
    },
    Item {
        action: Action::InsertBlock(BlockKind::Image),
    },
    Item {
        action: Action::InsertBlock(BlockKind::Video),
    },
    Item {
        action: Action::InsertBlock(BlockKind::Audio),
    },
];
const COMPOSITE_ITEMS: &[Item] = &[
    INSERT_ITEMS[0],
    INSERT_ITEMS[1],
    INSERT_ITEMS[2],
    INSERT_ITEMS[3],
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
const fn composite_branch_items(collapsed: bool) -> [Item; 8] {
    [
        INSERT_ITEMS[0],
        INSERT_ITEMS[1],
        INSERT_ITEMS[2],
        INSERT_ITEMS[3],
        Item {
            action: Action::SetBranchCollapsed(collapsed),
        },
        Item {
            action: Action::Duplicate,
        },
        Item {
            action: Action::Delete,
        },
        Item {
            action: Action::Inspect,
        },
    ]
}
const COMPOSITE_COLLAPSE_ITEMS: &[Item] = &composite_branch_items(true);
const COMPOSITE_EXPAND_ITEMS: &[Item] = &composite_branch_items(false);

static BLANK_ITEMS: std::sync::LazyLock<Vec<Item>> = std::sync::LazyLock::new(|| {
    crate::node_registry::NodeKindRegistry::creatable()
        .map(|entry| Item {
            action: Action::Create(entry.id),
        })
        .collect()
});

/// Localized label of a menu item.
pub(crate) fn label(item: Item, plugins: &PluginRegistry) -> String {
    let ui = crate::i18n::ui();
    match item.action {
        Action::Create(id) => {
            crate::node_registry::NodeKindRegistry::kind_name_with(KindId::from_u128(id), plugins)
        }
        Action::InsertBlock(BlockKind::Code) => ui.insert_code.to_owned(),
        Action::InsertBlock(BlockKind::Image) => ui.insert_image.to_owned(),
        Action::InsertBlock(BlockKind::Video) => ui.insert_video.to_owned(),
        Action::InsertBlock(BlockKind::Audio) => ui.insert_audio.to_owned(),
        Action::InsertBlock(_) => String::new(),
        Action::Duplicate => ui.duplicate_node.to_owned(),
        Action::Delete => ui.delete.to_owned(),
        Action::Inspect => ui.inspect_node.to_owned(),
        Action::SetBranchCollapsed(true) => ui.collapse_branch.to_owned(),
        Action::SetBranchCollapsed(false) => ui.expand_branch.to_owned(),
    }
}

/// Apply a menu action to shared app state. All writes go through the same
/// command path as other edits, so quick-create and node actions are undoable.
pub(crate) fn activate(
    state: &mut crate::app_state::AppState,
    menu: State,
    item: Item,
    _window: &Window,
) {
    if menu
        .node
        .is_some_and(|id| !state.engine.is_node_visible(id))
    {
        return;
    }
    match item.action {
        Action::Create(id) => {
            let kind = KindId::from_u128(id);
            let node = state.create_registered_kind(kind, menu.world);
            if state.engine.nodes().contains(node) {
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
                    &state.engine,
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
        // Handled by the canvas before this call: it owns the file picker.
        Action::InsertBlock(_) => {}
        Action::SetBranchCollapsed(collapsed) => {
            if let Some(id) = menu.node {
                set_branch_collapsed(state, id, collapsed);
            }
        }
    }
}

fn set_branch_collapsed(state: &mut crate::app_state::AppState, id: NodeId, enabled: bool) {
    if mindmap::branch_collapsed(&state.engine, id) != Some(!enabled) {
        return;
    }
    state.submit_payload(ResolvedCommand::SetNodeFlag {
        id,
        flag: crate::mindmap::BRANCH_COLLAPSED.bits(),
        enabled,
    });
    if mindmap::branch_collapsed(&state.engine, id) == Some(enabled) {
        state.selection.select(id);
        state.wiring.selected = None;
    }
}

pub(crate) fn paint(
    menu: &State,
    bounds: Bounds<Pixels>,
    hovered: Option<Item>,
    plugins: &PluginRegistry,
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
            &label(*item, plugins),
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
        let creates: Vec<_> = menu
            .items
            .iter()
            .filter_map(|item| match item.action {
                Action::Create(id) => Some(id),
                _ => None,
            })
            .collect();
        let expected: Vec<_> = [
            crate::node_registry::IMAGE,
            crate::node_registry::SIMPLE_NOTE,
            crate::node_registry::COMPOSITE,
            crate::node_registry::MEDIA_VIDEO,
            crate::node_registry::MEDIA_AUDIO,
        ]
        .into_iter()
        .chain({
            #[cfg(feature = "workflow")]
            {
                [
                    crate::node_registry::WORKFLOW_START,
                    crate::node_registry::WORKFLOW_INFO,
                    crate::node_registry::WORKFLOW_CONDITION,
                    crate::node_registry::WORKFLOW_END,
                    #[cfg(feature = "agent")]
                    crate::node_registry::WORKFLOW_LLM_STEP,
                    #[cfg(feature = "agent")]
                    crate::node_registry::WORKFLOW_TOOL,
                    #[cfg(feature = "agent")]
                    crate::node_registry::WORKFLOW_SUBGRAPH,
                ]
                .into_iter()
            }
            #[cfg(not(feature = "workflow"))]
            {
                std::iter::empty()
            }
        })
        .chain([
            crate::node_registry::TASK,
            crate::node_registry::DOCUMENT,
            crate::node_registry::EMPLOYEE,
        ])
        .collect();
        assert_eq!(menu.items.len(), expected.len());
        assert_eq!(creates, expected);
    }

    #[test]
    fn blank_creation_inside_group_uses_group_membership() {
        use pg_model::{ResolvedCommand as Cmd, Transform2D};

        let mut state = crate::app_state::tests::test_state();
        let group = pg_model::NodeId::new();
        let transform = Transform2D::at(100., 80., 260., 180.);
        state.submit_payloads(vec![
            Cmd::AddNode {
                id: group,
                kind: pg_model::GROUP_KIND,
                parent: None,
                position: 0,
                transform,
            },
            Cmd::ResizeNode {
                id: group,
                transform,
                mode: pg_model::SizeAdjust::Manual,
            },
        ]);
        let world = pg_model::Point2D::from_f64(180., 140.);
        assert_eq!(state.group_at(world), Some(group));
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
    fn composite_menu_offers_code_and_all_media_blocks() {
        use pg_model::{KindId, Point2D};

        let mut state = crate::app_state::tests::test_state();
        let id = state.create_kind_at(
            KindId::from_u128(crate::node_registry::COMPOSITE),
            Point2D::ORIGIN,
        );
        let menu = State::new((0., 0.), Point2D::ORIGIN, Some(id))
            .with_node_actions(&state.engine)
            .with_plugins(state.plugins());
        let inserts: Vec<_> = menu
            .items
            .iter()
            .filter_map(|item| match item.action {
                Action::InsertBlock(kind) => Some(kind),
                _ => None,
            })
            .collect();
        assert_eq!(
            inserts,
            [
                BlockKind::Code,
                BlockKind::Image,
                BlockKind::Video,
                BlockKind::Audio,
            ]
        );
        for kind in [
            BlockKind::Code,
            BlockKind::Image,
            BlockKind::Video,
            BlockKind::Audio,
        ] {
            assert!(
                !label(
                    Item {
                        action: Action::InsertBlock(kind)
                    },
                    state.plugins()
                )
                .is_empty()
            );
        }
    }

    #[test]
    fn simple_note_menu_has_no_insert_items_and_blank_menu_lists_it() {
        use pg_model::{KindId, Point2D};

        let mut state = crate::app_state::tests::test_state();
        let id = state.create_kind_at(
            KindId::from_u128(crate::node_registry::SIMPLE_NOTE),
            Point2D::ORIGIN,
        );
        let menu = State::new((0., 0.), Point2D::ORIGIN, Some(id))
            .with_node_actions(&state.engine)
            .with_plugins(state.plugins());
        assert_eq!(menu.items.as_ref(), NODE_ITEMS);
        assert!(
            menu.items
                .iter()
                .all(|item| !matches!(item.action, Action::InsertBlock(_)))
        );
        let blank = State::new((0., 0.), Point2D::ORIGIN, None).with_plugins(state.plugins());
        assert!(blank.items.iter().any(|item| {
            matches!(item.action, Action::Create(kind) if kind == crate::node_registry::SIMPLE_NOTE)
        }));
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
    fn branch_menu_keeps_nested_folds_and_hides_hits_and_incident_wires() {
        use crate::mindmap::Direction;
        use pg_interaction::{tool::hit_test, wires::WireLayout};
        use pg_model::{EdgeId, Endpoint, Fixed, Point2D};

        let mut state = crate::app_state::tests::test_state();
        let kind = KindId::from_u128(crate::node_registry::IMAGE);
        let root = state.create_kind_at(kind, Point2D::ORIGIN);
        let child = state.create_child_node(root, kind).unwrap();
        let leaf = state.create_child_node(child, kind).unwrap();
        let outside = state.create_kind_at(kind, Point2D::from_f64(700., 500.));
        let inside_link = EdgeId::new();
        let outside_link = EdgeId::new();
        for (id, source) in [(inside_link, leaf), (outside_link, root)] {
            state.submit_payload(ResolvedCommand::AddEdge {
                id,
                kind,
                source,
                target: outside,
            });
        }
        let menu = |document: &Document, id| {
            State::new((0., 0.), Point2D::ORIGIN, Some(id)).with_node_actions(document)
        };
        let leaf_center = state
            .engine
            .spatial()
            .bounds_of(leaf)
            .unwrap()
            .rect
            .center();
        assert_eq!(hit_test(&state.engine, leaf_center), Some(leaf));
        assert_eq!(menu(&state.engine, outside).items.as_ref(), NODE_ITEMS);
        assert_eq!(menu(&state.engine, leaf).items.as_ref(), NODE_ITEMS);
        assert_eq!(menu(&state.engine, root).items.as_ref(), COLLAPSE_ITEMS);

        let edges = state.engine.edges().clone();
        set_branch_collapsed(&mut state, child, true);
        let history = state.engine.undo_manager().len();
        set_branch_collapsed(&mut state, root, true);
        assert_eq!(state.engine.undo_manager().len(), history + 1);
        assert_eq!(menu(&state.engine, root).items.as_ref(), EXPAND_ITEMS);
        assert_eq!(
            mindmap::navigate(&state.engine, root, Direction::Right),
            None
        );
        assert_eq!(
            mindmap::navigate(&state.engine, child, Direction::Left),
            None
        );
        let wires = WireLayout::new(&state.engine, Fixed::ONE);
        assert_eq!(
            wires.paths.keys().copied().collect::<Vec<_>>(),
            [outside_link]
        );
        assert!(
            !wires
                .ports
                .keys()
                .any(|p: &Endpoint| [child, leaf].contains(&p.node))
        );
        assert_eq!(hit_test(&state.engine, leaf_center), None);
        assert_eq!(state.engine.edges(), &edges);
        assert!(state.undo());
        assert!(state.engine.is_node_visible(child));
        assert!(!state.engine.is_node_visible(leaf));
        state.selection.select(child);
        assert!(state.redo());
        assert!(state.selection.is_empty());
        let reloaded =
            mindmap::attach(Document::from_bytes(&state.engine.to_bytes().unwrap()).unwrap());
        assert_eq!(menu(&reloaded, root).items.as_ref(), EXPAND_ITEMS);
        assert!(!reloaded.is_node_visible(child));
        assert!(!reloaded.is_node_visible(leaf));

        set_branch_collapsed(&mut state, root, false);
        assert_eq!(menu(&state.engine, child).items.as_ref(), EXPAND_ITEMS);
        assert!(!state.engine.is_node_visible(leaf));
        set_branch_collapsed(&mut state, child, false);
        assert_eq!(hit_test(&state.engine, leaf_center), Some(leaf));
        assert!(
            WireLayout::new(&state.engine, Fixed::ONE)
                .paths
                .contains_key(&inside_link)
        );
    }

    #[test]
    fn quick_create_uses_registry_size_and_is_undoable() {
        use crate::app_state::tests::test_state;
        let mut state = test_state();
        let center = pg_model::Point2D::from_f64(123., 456.);
        let before = state.engine.nodes().len();
        let id = state.create_kind_at(
            pg_model::KindId::from_u128(crate::node_registry::IMAGE),
            center,
        );
        assert_eq!(state.engine.nodes().len(), before + 1);
        let node = state.engine.nodes().get(id).unwrap();
        assert_eq!(
            node.kind,
            pg_model::KindId::from_u128(crate::node_registry::IMAGE)
        );
        let expected =
            crate::node_registry::NodeKindRegistry::default_size_with(node.kind, state.plugins());
        assert_eq!(node.transform.size, expected);
        let actual_center = node.transform.position
            + pg_model::Vector2D::from_f64(
                node.transform.size.width.to_f64() / 2.,
                node.transform.size.height.to_f64() / 2.,
            );
        assert_eq!(actual_center, center);
        assert!(state.undo());
        assert_eq!(state.engine.nodes().len(), before);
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

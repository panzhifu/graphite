//! Unified registry for built-in node kinds.
//!
//! This is the single source of truth for kind IDs, display names, ports and
//! default sizes. Adding a built-in kind should only require one entry here
//! plus its panel definition in `node_ui`; menus, shortcuts and creation all
//! read from this table.

use pg_model::{KindId, Size2D};

pub(crate) const RECT: u128 = 1;
pub(crate) const ELLIPSE: u128 = 2;
pub(crate) const TEXT: u128 = 3;
pub(crate) const IMAGE: u128 = 4;
pub(crate) const GROUP: u128 = pg_model::GROUP_KIND.get().as_u128();
pub(crate) const MEDIA_AUDIO: u128 = 7;
pub(crate) const MEDIA_VIDEO: u128 = 8;
pub(crate) const STORYBOARD: u128 = crate::node_ui::STORYBOARD;

/// One built-in node kind. All fields are static so the registry can be a
/// constant table with no runtime allocation.
#[derive(Clone, Copy)]
pub(crate) struct NodeKindEntry {
    pub id: u128,
    pub name: fn() -> &'static str,
    pub default_size: (f64, f64),
    pub creatable: bool,
}

impl NodeKindEntry {
    pub const fn new(
        id: u128,
        name: fn() -> &'static str,
        size: (f64, f64),
        creatable: bool,
    ) -> Self {
        Self {
            id,
            name,
            default_size: size,
            creatable,
        }
    }
    pub fn kind(self) -> KindId {
        KindId::from_u128(self.id)
    }
}

const SHAPE_SIZE: (f64, f64) = crate::app_state::DEFAULT_SHAPE_SIZE;

const ENTRIES: &[NodeKindEntry] = &[
    NodeKindEntry::new(RECT, || crate::i18n::ui().rectangle, SHAPE_SIZE, true),
    NodeKindEntry::new(ELLIPSE, || crate::i18n::ui().ellipse, SHAPE_SIZE, true),
    NodeKindEntry::new(TEXT, || crate::i18n::ui().text, SHAPE_SIZE, true),
    NodeKindEntry::new(IMAGE, || crate::i18n::ui().image, SHAPE_SIZE, true),
    NodeKindEntry::new(
        STORYBOARD,
        || crate::i18n::ui().storyboard,
        (288., 0.),
        true,
    ),
    NodeKindEntry::new(GROUP, || crate::i18n::ui().group, SHAPE_SIZE, false),
    NodeKindEntry::new(MEDIA_VIDEO, || crate::i18n::ui().video, SHAPE_SIZE, true),
    NodeKindEntry::new(MEDIA_AUDIO, || crate::i18n::ui().audio, SHAPE_SIZE, true),
];

pub(crate) struct NodeKindRegistry;

impl NodeKindRegistry {
    pub fn all() -> impl Iterator<Item = &'static NodeKindEntry> {
        ENTRIES.iter()
    }
    pub fn creatable() -> impl Iterator<Item = &'static NodeKindEntry> {
        ENTRIES.iter().filter(|entry| entry.creatable)
    }
    pub fn entry(kind: KindId) -> Option<&'static NodeKindEntry> {
        ENTRIES
            .iter()
            .find(|entry| entry.id == kind.get().as_u128())
    }
    pub fn kind_name(kind: KindId) -> &'static str {
        Self::entry(kind).map_or(crate::i18n::ui().node, |entry| (entry.name)())
    }
    /// Default footprint of a kind, in world units. A zero height means the
    /// kind uses its panel's measured size instead.
    pub fn default_size(kind: KindId) -> Size2D {
        let entry = Self::entry(kind);
        let measured = crate::node_ui::panel(kind).map(|panel| panel.size(false));
        match (entry, measured) {
            (_, Some(size)) if size.height.to_f64() > 0. => size,
            (Some(entry), _) if entry.default_size.1 > 0. => {
                Size2D::from_f64(entry.default_size.0, entry.default_size.1)
            }
            _ => Size2D::from_f64(SHAPE_SIZE.0, SHAPE_SIZE.1),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_builtin_kinds_are_registered_once() {
        let ids: Vec<_> = NodeKindRegistry::all().map(|entry| entry.id).collect();
        assert_eq!(
            ids,
            [
                RECT,
                ELLIPSE,
                TEXT,
                IMAGE,
                STORYBOARD,
                GROUP,
                MEDIA_VIDEO,
                MEDIA_AUDIO
            ]
        );
        let mut unique = ids.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), ids.len());
    }

    #[test]
    fn group_is_registered_but_created_only_from_selection() {
        assert_eq!(NodeKindRegistry::creatable().count(), ENTRIES.len() - 1);
        assert!(
            !NodeKindRegistry::entry(pg_model::GROUP_KIND)
                .unwrap()
                .creatable
        );
        assert!(NodeKindRegistry::entry(KindId::from_u128(99)).is_none());
    }

    #[test]
    fn legacy_kind_ids_are_preserved() {
        assert_eq!(RECT, 1);
        assert_eq!(ELLIPSE, 2);
        assert_eq!(TEXT, 3);
        assert_eq!(IMAGE, 4);
        assert_eq!(STORYBOARD, 5);
        assert_eq!(GROUP, 6);
        assert_eq!(MEDIA_AUDIO, 7);
        assert_eq!(MEDIA_VIDEO, 8);
    }

    #[test]
    fn default_sizes_match_shape_and_storyboard() {
        assert_eq!(
            NodeKindRegistry::default_size(KindId::from_u128(RECT)),
            Size2D::from_f64(SHAPE_SIZE.0, SHAPE_SIZE.1),
        );
        let storyboard_size = crate::node_ui::panel(KindId::from_u128(STORYBOARD))
            .unwrap()
            .size(false);
        assert_eq!(
            NodeKindRegistry::default_size(KindId::from_u128(STORYBOARD)),
            storyboard_size,
        );
    }
}

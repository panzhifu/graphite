use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::{Chord, KeyCombo, KeyParseError};

/// String action ID with built-in constants.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ActionId(pub String);

impl ActionId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ActionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Built-in action IDs. Plugins may define their own strings.
pub mod actions {
    use super::ActionId;

    pub const NEW_PROJECT: &str = "project.new";
    pub const OPEN_PROJECT: &str = "project.open";
    pub const NEW_CANVAS: &str = "canvas.new";
    pub const CLOSE_TAB: &str = "canvas.close";
    pub const SAVE_ALL: &str = "project.save_all";
    pub const SAVE: &str = "document.save";
    pub const SAVE_AS: &str = "document.save_as";
    pub const UNDO: &str = "document.undo";
    pub const REDO: &str = "document.redo";
    pub const DELETE: &str = "canvas.delete";
    pub const SELECT_ALL: &str = "canvas.select_all";
    pub const FIND: &str = "canvas.find";
    pub const MOVE_LEFT: &str = "canvas.move_left";
    pub const MOVE_RIGHT: &str = "canvas.move_right";
    pub const MOVE_UP: &str = "canvas.move_up";
    pub const MOVE_DOWN: &str = "canvas.move_down";
    pub const ZOOM_IN: &str = "canvas.zoom_in";
    pub const ZOOM_OUT: &str = "canvas.zoom_out";
    pub const COPY: &str = "canvas.copy";
    pub const CUT: &str = "canvas.cut";
    pub const PASTE: &str = "canvas.paste";
    pub const GROUP: &str = "canvas.group";
    pub const UNGROUP: &str = "canvas.ungroup";

    pub fn action(id: &str) -> ActionId {
        ActionId::new(id)
    }
}

/// String context ID.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ContextId(pub String);

impl ContextId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ContextId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

pub mod contexts {
    use super::ContextId;

    pub const GLOBAL: &str = "global";
    pub const CANVAS: &str = "canvas";
    pub const TEXT_EDIT: &str = "text_edit";

    pub fn context(id: &str) -> ContextId {
        ContextId::new(id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    pub chord: Chord,
    pub action: ActionId,
    pub context: ContextId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindConflict {
    pub chord: Chord,
    pub context: ContextId,
    pub existing: ActionId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShortcutError {
    Conflict(BindConflict),
    EmptyChord,
    InvalidJson(String),
    UnsupportedKey(KeyParseError),
}

impl fmt::Display for ShortcutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict(conflict) => write!(
                f,
                "shortcut '{}' in context '{}' is already bound to '{}'",
                conflict.chord, conflict.context, conflict.existing
            ),
            Self::EmptyChord => f.write_str("chord must not be empty"),
            Self::InvalidJson(error) => write!(f, "invalid keymap JSON: {error}"),
            Self::UnsupportedKey(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ShortcutError {}

impl pg_error::StructuredError for ShortcutError {
    fn code(&self) -> pg_error::ErrorCode {
        match self {
            Self::InvalidJson(_) => pg_error::ErrorCode::ConfigParseFailed,
            Self::Conflict(_) => pg_error::ErrorCode::InvalidArgument,
            Self::EmptyChord | Self::UnsupportedKey(_) => pg_error::ErrorCode::InvalidShortcut,
        }
    }

    fn fields(&self) -> std::collections::BTreeMap<String, String> {
        let mut fields = std::collections::BTreeMap::new();
        match self {
            Self::Conflict(conflict) => {
                fields.insert("chord".into(), conflict.chord.to_string());
                fields.insert("context".into(), conflict.context.to_string());
                fields.insert("existing_action".into(), conflict.existing.to_string());
            }
            Self::EmptyChord => {}
            Self::InvalidJson(error) => {
                fields.insert("parse_error".into(), error.clone());
            }
            Self::UnsupportedKey(error) => {
                fields.insert("reason".into(), error.message.clone());
            }
        }
        fields
    }
}

impl From<ShortcutError> for pg_error::AppError {
    fn from(error: ShortcutError) -> Self {
        pg_error::AppError::from_structured(error)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Config {
    version: u32,
    bindings: Vec<ConfigBinding>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ConfigBinding {
    chord: Vec<String>,
    action: Option<String>,
    context: String,
}

const CONFIG_VERSION: u32 = 1;

/// Registry of shortcut bindings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keymap {
    bindings: std::collections::BTreeMap<(Chord, ContextId), ActionId>,
}

impl Default for Keymap {
    fn default() -> Self {
        Self::default_keymap()
    }
}

impl Keymap {
    pub fn new() -> Self {
        Self {
            bindings: std::collections::BTreeMap::new(),
        }
    }

    pub fn default_keymap() -> Self {
        let global = ContextId::new(contexts::GLOBAL);
        let canvas = ContextId::new(contexts::CANVAS);
        let text = ContextId::new(contexts::TEXT_EDIT);
        let mut map = Self::new();
        for (chord, action, context) in [
            ("Ctrl+Shift+N", actions::NEW_PROJECT, &global),
            ("Ctrl+O", actions::OPEN_PROJECT, &global),
            ("Ctrl+N", actions::NEW_CANVAS, &global),
            ("Ctrl+W", actions::CLOSE_TAB, &global),
            ("Ctrl+Alt+S", actions::SAVE_ALL, &global),
            ("Ctrl+Shift+S", actions::SAVE_AS, &global),
            ("Ctrl+S", actions::SAVE, &global),
            ("Super+S", actions::SAVE, &global),
            ("Ctrl+K, Ctrl+S", actions::SAVE_AS, &global),
            ("Super+K, Super+S", actions::SAVE_AS, &global),
            ("Ctrl+Z", actions::UNDO, &global),
            ("Ctrl+Shift+Z", actions::REDO, &global),
            ("Super+Z", actions::UNDO, &global),
            ("Super+Shift+Z", actions::REDO, &global),
            ("Delete", actions::DELETE, &canvas),
            ("Backspace", actions::DELETE, &canvas),
            ("Ctrl+Backspace", actions::DELETE, &canvas),
            ("Super+Backspace", actions::DELETE, &canvas),
            ("Ctrl+A", actions::SELECT_ALL, &canvas),
            ("Super+A", actions::SELECT_ALL, &canvas),
            ("Ctrl+F", actions::FIND, &canvas),
            ("Super+F", actions::FIND, &canvas),
            ("Shift+ArrowLeft", actions::MOVE_LEFT, &canvas),
            ("Shift+ArrowRight", actions::MOVE_RIGHT, &canvas),
            ("Shift+ArrowUp", actions::MOVE_UP, &canvas),
            ("Shift+ArrowDown", actions::MOVE_DOWN, &canvas),
            ("Ctrl+0", actions::ZOOM_IN, &canvas),
            ("Ctrl+9", actions::ZOOM_OUT, &canvas),
            ("Super+0", actions::ZOOM_IN, &canvas),
            ("Super+9", actions::ZOOM_OUT, &canvas),
            ("Ctrl+C", actions::COPY, &canvas),
            ("Super+C", actions::COPY, &canvas),
            ("Ctrl+X", actions::CUT, &canvas),
            ("Super+X", actions::CUT, &canvas),
            ("Ctrl+V", actions::PASTE, &canvas),
            ("Super+V", actions::PASTE, &canvas),
            ("Ctrl+G", actions::GROUP, &canvas),
            ("Super+G", actions::GROUP, &canvas),
            ("Ctrl+Shift+G", actions::UNGROUP, &canvas),
            ("Super+Shift+G", actions::UNGROUP, &canvas),
            ("Ctrl+A", actions::SELECT_ALL, &text),
        ] {
            map.raw_bind(
                Chord::from_str(chord).expect("default chord is valid"),
                ActionId::new(action),
                context.clone(),
            )
            .expect("default bindings do not conflict");
        }
        map
    }

    fn raw_bind(
        &mut self,
        chord: Chord,
        action: ActionId,
        context: ContextId,
    ) -> Result<(), ShortcutError> {
        if chord.is_empty() {
            return Err(ShortcutError::EmptyChord);
        }
        let key = (chord.clone(), context.clone());
        if let Some(existing) = self.bindings.get(&key) {
            if *existing == action {
                return Ok(());
            }
            log::warn!(target: "pg_shortcuts", "binding conflict: '{}' in '{}' already bound to '{}', rejecting '{}'", chord, context, existing, action);
            return Err(ShortcutError::Conflict(BindConflict {
                chord,
                context,
                existing: existing.clone(),
            }));
        }
        self.bindings.insert(key, action);
        Ok(())
    }

    pub fn bind(
        &mut self,
        chord: Chord,
        action: ActionId,
        context: ContextId,
    ) -> Result<(), ShortcutError> {
        self.raw_bind(chord, action, context)
    }

    pub fn unbind(&mut self, chord: &Chord, context: &ContextId) -> Option<ActionId> {
        self.bindings.remove(&(chord.clone(), context.clone()))
    }

    pub fn bindings(&self) -> Vec<Binding> {
        self.bindings
            .iter()
            .map(|((chord, context), action)| Binding {
                chord: chord.clone(),
                action: action.clone(),
                context: context.clone(),
            })
            .collect()
    }

    pub fn bindings_for(&self, action: &ActionId) -> Vec<Binding> {
        self.bindings()
            .into_iter()
            .filter(|binding| binding.action == *action)
            .collect()
    }

    pub fn action_for(&self, chord: &Chord, context: &ContextId) -> Option<&ActionId> {
        self.bindings
            .get(&(chord.clone(), context.clone()))
            .or_else(|| {
                self.bindings
                    .get(&(chord.clone(), ContextId::new(contexts::GLOBAL)))
            })
    }

    /// Whether any binding in the context starts with the given chord but is
    /// longer than it.
    pub fn has_longer_prefix(&self, prefix: &Chord, context: &ContextId) -> bool {
        self.bindings().iter().any(|binding| {
            binding.chord.0.len() > prefix.0.len()
                && binding.chord.0.starts_with(&prefix.0)
                && context_matches(&binding.context, context)
        })
    }

    pub fn to_json(&self) -> Result<String, ShortcutError> {
        let config = Config {
            version: CONFIG_VERSION,
            bindings: self
                .bindings()
                .iter()
                .map(|binding| ConfigBinding {
                    chord: binding.chord.0.iter().map(ToString::to_string).collect(),
                    action: Some(binding.action.to_string()),
                    context: binding.context.to_string(),
                })
                .collect(),
        };
        serde_json::to_string_pretty(&config)
            .map_err(|error| ShortcutError::InvalidJson(error.to_string()))
    }

    /// Load user config as an incremental overlay on top of the defaults.
    /// `action: null` unbinds the matching default.
    pub fn from_json(input: &str) -> Result<Self, ShortcutError> {
        Self::apply_config(Self::default_keymap(), input)
    }

    /// Load a full config (as produced by `to_json`) without applying defaults.
    pub fn from_json_full(input: &str) -> Result<Self, ShortcutError> {
        Self::apply_config(Self::new(), input)
    }

    fn apply_config(mut map: Self, input: &str) -> Result<Self, ShortcutError> {
        let config: Config = serde_json::from_str(input)
            .map_err(|error| ShortcutError::InvalidJson(error.to_string()))?;
        if config.version != CONFIG_VERSION {
            return Err(ShortcutError::InvalidJson(format!(
                "unsupported keymap version {}",
                config.version
            )));
        }
        let mut inherited: std::collections::BTreeSet<_> = map.bindings.keys().cloned().collect();
        for entry in config.bindings {
            let chord = Chord(
                entry
                    .chord
                    .iter()
                    .map(|value| KeyCombo::from_str(value))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(ShortcutError::UnsupportedKey)?,
            );
            let context = ContextId::new(entry.context);
            // User bindings override defaults, but conflicting user entries
            // within the same overlay remain errors.
            if inherited.remove(&(chord.clone(), context.clone())) {
                map.unbind(&chord, &context);
            }
            match entry.action {
                Some(action) => map.raw_bind(chord, ActionId::new(action), context)?,
                None => {
                    map.unbind(&chord, &context);
                }
            }
        }
        Ok(map)
    }
}

fn context_matches(binding_context: &ContextId, input: &ContextId) -> bool {
    binding_context == input || binding_context.as_str() == contexts::GLOBAL
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chord(value: &str) -> Chord {
        Chord::from_str(value).unwrap()
    }

    #[test]
    fn single_binding_and_context_fallback() {
        let map = Keymap::default_keymap();
        let canvas = ContextId::new(contexts::CANVAS);
        assert_eq!(
            map.action_for(&chord("Ctrl+S"), &canvas).unwrap().as_str(),
            actions::SAVE
        );
        assert_eq!(
            map.action_for(&chord("Delete"), &canvas).unwrap().as_str(),
            actions::DELETE
        );
        assert!(
            map.action_for(&chord("Delete"), &ContextId::new(contexts::GLOBAL))
                .is_none()
        );
    }

    #[test]
    fn find_shortcuts_only_apply_to_canvas() {
        let map = Keymap::default_keymap();
        let canvas = ContextId::new(contexts::CANVAS);
        for keys in ["Ctrl+F", "Super+F"] {
            let chord = chord(keys);
            assert_eq!(
                map.action_for(&chord, &canvas).map(ActionId::as_str),
                Some(actions::FIND)
            );
            for context in [contexts::TEXT_EDIT, contexts::GLOBAL] {
                assert!(map.action_for(&chord, &ContextId::new(context)).is_none());
            }
        }
    }

    #[test]
    fn default_keymap_covers_mac_and_backspace_variants() {
        let map = Keymap::default_keymap();
        let global = ContextId::new(contexts::GLOBAL);
        let canvas = ContextId::new(contexts::CANVAS);
        assert_eq!(
            map.action_for(&chord("Super+S"), &global).unwrap().as_str(),
            actions::SAVE
        );
        assert_eq!(
            map.action_for(&chord("Super+Z"), &global).unwrap().as_str(),
            actions::UNDO
        );
        assert_eq!(
            map.action_for(&chord("Backspace"), &canvas)
                .unwrap()
                .as_str(),
            actions::DELETE
        );
        assert_eq!(
            map.action_for(&chord("Super+0"), &canvas).unwrap().as_str(),
            actions::ZOOM_IN
        );
    }

    #[test]
    fn conflict_is_rejected() {
        let mut map = Keymap::new();
        let global = ContextId::new(contexts::GLOBAL);
        map.bind(chord("Ctrl+S"), ActionId::new("a"), global.clone())
            .unwrap();
        let error = map
            .bind(chord("Ctrl+S"), ActionId::new("b"), global)
            .unwrap_err();
        assert!(matches!(error, ShortcutError::Conflict(_)));
    }

    #[test]
    fn unbind_rebind_and_query() {
        let mut map = Keymap::new();
        let global = ContextId::new(contexts::GLOBAL);
        map.bind(chord("Ctrl+Q"), ActionId::new("quit"), global.clone())
            .unwrap();
        assert_eq!(map.bindings_for(&ActionId::new("quit")).len(), 1);
        assert!(map.unbind(&chord("Ctrl+Q"), &global).is_some());
        assert!(map.action_for(&chord("Ctrl+Q"), &global).is_none());
        map.bind(chord("Ctrl+Q"), ActionId::new("quit_again"), global.clone())
            .unwrap();
        assert_eq!(
            map.action_for(&chord("Ctrl+Q"), &global).unwrap().as_str(),
            "quit_again"
        );
    }

    #[test]
    fn json_overlay_and_unbind() {
        let json = r#"{
            "version": 1,
            "bindings": [
                { "chord": ["Ctrl+Shift+S"], "action": "document.save", "context": "global" },
                { "chord": ["Ctrl+S"], "action": null, "context": "global" }
            ]
        }"#;
        let map = Keymap::from_json(json).unwrap();
        assert!(
            map.action_for(&chord("Ctrl+S"), &ContextId::new(contexts::GLOBAL))
                .is_none()
        );
        assert_eq!(
            map.action_for(&chord("Ctrl+Shift+S"), &ContextId::new(contexts::GLOBAL))
                .unwrap()
                .as_str(),
            actions::SAVE
        );
        let restored = Keymap::from_json_full(&map.to_json().unwrap()).unwrap();
        assert_eq!(map, restored);
    }

    #[test]
    fn project_shortcuts_are_distinct_and_duplicate_overrides_are_rejected() {
        let map = Keymap::default_keymap();
        let canvas = ContextId::new(contexts::CANVAS);
        for (keys, action) in [
            ("Ctrl+N", actions::NEW_CANVAS),
            ("Ctrl+Shift+N", actions::NEW_PROJECT),
            ("Ctrl+O", actions::OPEN_PROJECT),
            ("Ctrl+W", actions::CLOSE_TAB),
            ("Ctrl+Shift+S", actions::SAVE_AS),
            ("Ctrl+Alt+S", actions::SAVE_ALL),
        ] {
            assert_eq!(
                map.action_for(&chord(keys), &canvas).unwrap().as_str(),
                action
            );
        }
        assert!(Keymap::from_json(r#"{"version":1,"bindings":[{"chord":["Ctrl+N"],"action":"first","context":"global"},{"chord":["Ctrl+N"],"action":"second","context":"global"}]}"#).is_err());
    }
}

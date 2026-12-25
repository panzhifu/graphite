//! UI copy for Graphite, loaded from per-language TOML files
//! (`assets/i18n/<locale>.toml`). The locale is chosen from
//! `config.appearance.locale` at startup; see `Language::parse`, which maps
//! `zh*` to Chinese and everything else to English. The document data model
//! stays language-neutral (port labels, node names etc. are never translated).

use crate::i18n::keys::Messages;
use gpui_kit::{App, SharedString};
use std::{
    collections::BTreeMap,
    sync::{
        OnceLock,
        atomic::{AtomicU8, Ordering},
    },
};

pub(crate) mod keys;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Language {
    Chinese,
    TraditionalChinese,
    English,
    Spanish,
    German,
    Japanese,
    Korean,
    French,
    Russian,
    Turkish,
    Portuguese,
}

impl Language {
    /// All supported languages, in the same order as `index()` / `from_index()`.
    pub(crate) const ALL: [Language; 11] = [
        Self::Chinese,
        Self::TraditionalChinese,
        Self::English,
        Self::Spanish,
        Self::German,
        Self::Japanese,
        Self::Korean,
        Self::French,
        Self::Russian,
        Self::Turkish,
        Self::Portuguese,
    ];

    pub fn parse(tag: &str) -> Self {
        let normalized = tag.trim().to_ascii_lowercase().replace(['-', '_'], "-");
        match normalized.as_str() {
            "zh-tw" | "zh-hant" | "zh-hk" | "zh-mo" => Self::TraditionalChinese,
            tag if tag.starts_with("zh") => Self::Chinese,
            tag if tag.starts_with("es") => Self::Spanish,
            tag if tag.starts_with("de") => Self::German,
            tag if tag.starts_with("ja") => Self::Japanese,
            tag if tag.starts_with("ko") => Self::Korean,
            tag if tag.starts_with("fr") => Self::French,
            tag if tag.starts_with("ru") => Self::Russian,
            tag if tag.starts_with("tr") => Self::Turkish,
            tag if tag.starts_with("pt") => Self::Portuguese,
            _ => Self::English,
        }
    }
    pub fn code(self) -> &'static str {
        match self {
            Self::Chinese => "zh-CN",
            Self::TraditionalChinese => "zh-TW",
            Self::English => "en",
            Self::Spanish => "es-ES",
            Self::German => "de-DE",
            Self::Japanese => "ja-JP",
            Self::Korean => "ko-KR",
            Self::French => "fr-FR",
            Self::Russian => "ru-RU",
            Self::Turkish => "tr-TR",
            Self::Portuguese => "pt-BR",
        }
    }
    /// Display name of the language in its own script, shown on the switch row.
    pub fn name(self) -> &'static str {
        match self {
            Self::Chinese => "简体中文",
            Self::TraditionalChinese => "繁體中文",
            Self::English => "English",
            Self::Spanish => "Español",
            Self::German => "Deutsch",
            Self::Japanese => "日本語",
            Self::Korean => "한국어",
            Self::French => "Français",
            Self::Russian => "Русский",
            Self::Turkish => "Türkçe",
            Self::Portuguese => "Português",
        }
    }
    fn index(self) -> u8 {
        match self {
            Self::Chinese => 0,
            Self::TraditionalChinese => 1,
            Self::English => 2,
            Self::Spanish => 3,
            Self::German => 4,
            Self::Japanese => 5,
            Self::Korean => 6,
            Self::French => 7,
            Self::Russian => 8,
            Self::Turkish => 9,
            Self::Portuguese => 10,
        }
    }
    fn from_index(index: u8) -> Self {
        Self::ALL
            .get(index as usize)
            .copied()
            .unwrap_or(Self::Chinese)
    }
    fn locale_file(self) -> &'static str {
        match self {
            Self::Chinese => include_str!("../../assets/i18n/zh-CN.toml"),
            Self::TraditionalChinese => include_str!("../../assets/i18n/zh-TW.toml"),
            Self::English => include_str!("../../assets/i18n/en.toml"),
            Self::Spanish => include_str!("../../assets/i18n/es-ES.toml"),
            Self::German => include_str!("../../assets/i18n/de-DE.toml"),
            Self::Japanese => include_str!("../../assets/i18n/ja-JP.toml"),
            Self::Korean => include_str!("../../assets/i18n/ko-KR.toml"),
            Self::French => include_str!("../../assets/i18n/fr-FR.toml"),
            Self::Russian => include_str!("../../assets/i18n/ru-RU.toml"),
            Self::Turkish => include_str!("../../assets/i18n/tr-TR.toml"),
            Self::Portuguese => include_str!("../../assets/i18n/pt-BR.toml"),
        }
    }
    pub fn counts(self, nodes: usize, selected: usize) -> (String, String) {
        let m = self.messages();
        let selected = m
            .selection_count
            .replace("{selected}", &selected.to_string());
        if nodes == 1 {
            (m.node_count_singular.to_owned(), selected)
        } else {
            (
                m.node_count.replace("{nodes}", &nodes.to_string()),
                selected,
            )
        }
    }
    fn messages(self) -> &'static Messages {
        static MESSAGES: [OnceLock<Messages>; 11] = [const { OnceLock::new() }; 11];
        let table = |lang: Language| {
            let parsed: BTreeMap<String, String> = toml::from_str(lang.locale_file())
                .unwrap_or_else(|e| panic!("corrupt language file {}: {e}", lang.code()));
            crate::i18n::keys::from_table(&parsed, lang.code())
        };
        MESSAGES[self.index() as usize].get_or_init(|| table(self))
    }
}

/// Language in effect for the current session. Set at startup from the
/// configuration file and changed live from Settings ("语言" row).
static CURRENT: AtomicU8 = AtomicU8::new(0); // Language::Chinese

pub(crate) fn current() -> Language {
    Language::from_index(CURRENT.load(Ordering::Relaxed))
}
pub(crate) fn ui() -> &'static Messages {
    current().messages()
}

/// Switch the session language and refresh the UI. The caller persists the
/// choice to `config.appearance.locale` first so the next launch matches.
pub(crate) fn activate_with_plugins(
    language: Language,
    plugins: &pg_model::PluginRegistry,
    cx: &mut App,
) {
    CURRENT.store(language.index(), Ordering::Relaxed);
    gpui_kit::component::set_locale(language.code());
    crate::menu::register_with_plugins(cx, plugins);
    cx.refresh_windows();
}

impl Messages {
    pub fn hint(&self, hint: pg_interaction::wires::WireHint) -> &'static str {
        use pg_interaction::wires::WireHint::*;
        match hint {
            SplitFailed => self.split_failed,
            SelfConnection => self.self_wire,
            Direction => self.direction_error,
            Incompatible => self.type_error,
            Duplicate => self.duplicate,
            Occupied => self.occupied,
            Unavailable => self.unavailable,
            Conflict => self.conflict,
        }
    }

    pub fn side(&self, side: pg_model::PortSide) -> &'static str {
        use pg_model::PortSide::*;
        match side {
            Left => self.left,
            Right => self.right,
            Top => self.top,
            Bottom => self.bottom,
        }
    }
    pub fn port_direction(&self, d: pg_model::PortDirection) -> &'static str {
        match d {
            pg_model::PortDirection::Input => self.input,
            pg_model::PortDirection::Output => self.output,
        }
    }
    pub fn port_label<'a>(&self, port: &'a pg_model::Port) -> &'a str {
        match (port.id.as_str(), port.label.as_str()) {
            (
                "in" | "in_top" | "in_right" | "in_bottom" | "out" | "out_bottom" | "out_left"
                | "out_top",
                label,
            ) if label == port.id => self.port_direction(port.direction),
            ("in" | "in_top" | "in_right" | "in_bottom", "参考图") => self.reference,
            ("out" | "out_bottom" | "out_left" | "out_top", "图像") => self.image,
            ("out" | "out_bottom" | "out_left" | "out_top", "文本") => self.text,
            _ => &port.label,
        }
    }

    /// Friendly, localized name for a shortcut action id. Unknown or plugin
    /// actions fall back to their id so nothing disappears from the list.
    pub fn action_label(&self, action: &str) -> SharedString {
        match action {
            a if a == pg_shortcuts::actions::NEW_PROJECT => self.shortcut_action_new_project.into(),
            a if a == pg_shortcuts::actions::OPEN_PROJECT => {
                self.shortcut_action_open_project.into()
            }
            a if a == pg_shortcuts::actions::NEW_CANVAS => self.shortcut_action_new_canvas.into(),
            a if a == pg_shortcuts::actions::CLOSE_TAB => self.shortcut_action_close_tab.into(),
            a if a == pg_shortcuts::actions::SAVE_ALL => self.shortcut_action_save_all.into(),
            a if a == pg_shortcuts::actions::SAVE => self.shortcut_action_save.into(),
            a if a == pg_shortcuts::actions::SAVE_AS => self.shortcut_action_save_as.into(),
            a if a == pg_shortcuts::actions::UNDO => self.shortcut_action_undo.into(),
            a if a == pg_shortcuts::actions::REDO => self.shortcut_action_redo.into(),
            a if a == pg_shortcuts::actions::DELETE => self.shortcut_action_delete.into(),
            a if a == pg_shortcuts::actions::SELECT_ALL => self.shortcut_action_select_all.into(),
            a if a == pg_shortcuts::actions::FIND => self.shortcut_action_find.into(),
            a if a == pg_shortcuts::actions::ZOOM_IN => self.shortcut_action_zoom_in.into(),
            a if a == pg_shortcuts::actions::ZOOM_OUT => self.shortcut_action_zoom_out.into(),
            a if a == pg_shortcuts::actions::COPY => self.shortcut_action_copy.into(),
            a if a == pg_shortcuts::actions::CUT => self.shortcut_action_cut.into(),
            a if a == pg_shortcuts::actions::PASTE => self.shortcut_action_paste.into(),
            a if a == pg_shortcuts::actions::GROUP => self.shortcut_action_group.into(),
            a if a == pg_shortcuts::actions::UNGROUP => self.shortcut_action_ungroup.into(),
            _ => action.into(),
        }
    }
}

/// Localized base message for a structured error code. Callers append any
/// safe subject (for example a file or canvas name) themselves.
pub(crate) fn error_message(code: pg_error::ErrorCode) -> String {
    use pg_error::ErrorCode;
    let ui = ui();
    let text = match code {
        ErrorCode::ConfigParseFailed => ui.error_config_parse_failed,
        ErrorCode::ConfigReadFailed => ui.error_config_read_failed,
        ErrorCode::ConfigWriteFailed => ui.error_config_write_failed,
        ErrorCode::ProjectNotFound => ui.error_project_not_found,
        ErrorCode::ProjectVersionUnsupported => ui.error_project_version_unsupported,
        ErrorCode::ProjectCorrupted => ui.error_project_corrupted,
        ErrorCode::StorageIoError => ui.error_storage_io_error,
        ErrorCode::NodeTypeNotFound => ui.error_node_type_not_found,
        ErrorCode::UnknownNode => ui.error_unknown_node,
        ErrorCode::UnknownEdge => ui.error_unknown_edge,
        ErrorCode::PluginLoadFailed => ui.error_plugin_load_failed,
        ErrorCode::PermissionDenied => ui.error_permission_denied,
        ErrorCode::CommandRejected => ui.error_command_rejected,
        ErrorCode::InvalidArgument => ui.error_invalid_argument,
        ErrorCode::AgentHttpError => ui.error_agent_http_error,
        ErrorCode::AgentStreamError => ui.error_agent_stream_error,
        ErrorCode::InvalidName => ui.error_invalid_name,
        ErrorCode::RequiredInput => ui.error_required_input,
        ErrorCode::InvalidCredential => ui.error_invalid_credential,
        ErrorCode::CredentialFailed => ui.error_credential_failed,
        ErrorCode::InvalidShortcut => ui.error_invalid_shortcut,
        ErrorCode::ClipboardEmpty => ui.error_clipboard_empty,
        ErrorCode::InvalidFile => ui.error_invalid_file,
        ErrorCode::StaleData => ui.error_stale_data,
        ErrorCode::NoOpenCanvas => ui.error_no_open_canvas,
        ErrorCode::UpdateFailed => ui.error_update_failed,
        ErrorCode::Internal => ui.error_internal,
    };
    text.to_owned()
}

/// Public wrapper used by the shortcut settings page.
pub(crate) fn action_label(action: &str) -> SharedString {
    ui().action_label(action)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lang_name(lang: Language) -> &'static str {
        lang.code()
    }

    #[test]
    fn language_files_have_identical_complete_key_sets() {
        for lang in Language::ALL {
            let parsed: BTreeMap<String, String> =
                toml::from_str(lang.locale_file()).expect("language file must parse");
            let missing: Vec<_> = keys::KEYS
                .iter()
                .filter(|key| !parsed.contains_key(**key))
                .collect();
            let extra: Vec<_> = parsed
                .keys()
                .filter(|key| !keys::KEYS.contains(&key.as_str()))
                .collect();
            let empty: Vec<_> = parsed
                .iter()
                .filter(|(_, v)| v.is_empty())
                .map(|(k, _)| k.clone())
                .collect();
            assert!(
                missing.is_empty(),
                "i18n [{}] missing keys: {:?}",
                lang_name(lang),
                missing
            );
            assert!(
                extra.is_empty(),
                "i18n [{}] has keys not in code: {:?}",
                lang_name(lang),
                extra
            );
            assert!(
                empty.is_empty(),
                "i18n [{}] has empty values: {:?}",
                lang_name(lang),
                empty
            );
        }
    }

    #[test]
    fn every_error_code_has_a_localized_message() {
        for lang in Language::ALL {
            let parsed: BTreeMap<String, String> =
                toml::from_str(lang.locale_file()).expect("language file must parse");
            for code in pg_error::ErrorCode::ALL {
                let key = format!("error_{}", code.as_str().to_ascii_lowercase());
                assert!(
                    parsed.get(&key).is_some_and(|message| !message.is_empty()),
                    "i18n [{}] missing error message for {:?} ({key})",
                    lang_name(lang),
                    code
                );
            }
        }
    }

    #[test]
    fn parse_maps_locale_tags() {
        for tag in ["zh", "zh-CN", "ZH_hans", "zh-Hans-CN"] {
            assert_eq!(Language::parse(tag), Language::Chinese);
        }
        for tag in ["zh-TW", "zh-Hant", "zh_hk"] {
            assert_eq!(Language::parse(tag), Language::TraditionalChinese);
        }
        for (tag, expected) in [
            ("es-ES", Language::Spanish),
            ("de-DE", Language::German),
            ("ja-JP", Language::Japanese),
            ("ko-KR", Language::Korean),
            ("fr-FR", Language::French),
            ("ru-RU", Language::Russian),
            ("tr-TR", Language::Turkish),
            ("pt-BR", Language::Portuguese),
        ] {
            assert_eq!(Language::parse(tag), expected);
        }
        for tag in ["en", "en-GB", "unknown", ""] {
            assert_eq!(Language::parse(tag), Language::English);
        }
    }

    #[test]
    fn status_counts_follow_local_grammar() {
        assert_eq!(
            Language::English.counts(1, 1),
            ("1 node".into(), "1 selected".into())
        );
        assert_eq!(
            Language::Chinese.counts(3, 2),
            ("3 个节点".into(), "已选中 2".into())
        );
    }

    #[test]
    fn port_labels_preserve_project_data() {
        use pg_model::{Port, PortDirection};
        let mut port = Port::new("out", PortDirection::Output, "text");
        port.label = "文本".into();
        assert_eq!(Language::English.messages().port_label(&port), "Text");
        assert_eq!(Language::Chinese.messages().port_label(&port), "文本");
        port.label = "自定义名称".into();
        assert_eq!(Language::English.messages().port_label(&port), port.label);
    }
}

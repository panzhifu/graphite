use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    ZhCn,
    EnUs,
}

impl Language {
    pub fn toggle(self) -> Self {
        match self {
            Self::ZhCn => Self::EnUs,
            Self::EnUs => Self::ZhCn,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::EnUs => "en-US",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextKey {
    ThemeToggle,
    LanguageToggle,
    PinWindow,
    Minimize,
    Maximize,
    Close,
    Untitled,
    CloseTab,
    NewTab,
}

pub fn text(language: Language, key: TextKey) -> &'static str {
    match (language, key) {
        (Language::ZhCn, TextKey::ThemeToggle) => "切换主题",
        (Language::EnUs, TextKey::ThemeToggle) => "Switch theme",
        (Language::ZhCn, TextKey::LanguageToggle) => "切换语言",
        (Language::EnUs, TextKey::LanguageToggle) => "Switch language",
        (Language::ZhCn, TextKey::PinWindow) => "固定窗口（预留）",
        (Language::EnUs, TextKey::PinWindow) => "Pin window (reserved)",
        (Language::ZhCn, TextKey::Minimize) => "最小化",
        (Language::EnUs, TextKey::Minimize) => "Minimize",
        (Language::ZhCn, TextKey::Maximize) => "最大化 / 还原",
        (Language::EnUs, TextKey::Maximize) => "Maximize / Restore",
        (Language::ZhCn, TextKey::Close) => "关闭",
        (Language::EnUs, TextKey::Close) => "Close",
        (Language::ZhCn, TextKey::Untitled) => "未命名",
        (Language::EnUs, TextKey::Untitled) => "Untitled",
        (Language::ZhCn, TextKey::CloseTab) => "关闭标签页",
        (Language::EnUs, TextKey::CloseTab) => "Close tab",
        (Language::ZhCn, TextKey::NewTab) => "新建标签页",
        (Language::EnUs, TextKey::NewTab) => "New tab",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_toggle() {
        assert_eq!(Language::ZhCn.toggle(), Language::EnUs);
        assert_eq!(Language::EnUs.toggle(), Language::ZhCn);
    }

    #[test]
    fn text_is_localized() {
        assert_eq!(text(Language::ZhCn, TextKey::Close), "关闭");
        assert_eq!(text(Language::EnUs, TextKey::Close), "Close");
    }
}

use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum MaterialType {
    Text,
    Markdown,
    Image,
    File,
    Link,
    #[default]
    #[serde(other)]
    Unknown,
}

impl MaterialType {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Markdown => "markdown",
            Self::Image => "image",
            Self::File => "file",
            Self::Link => "link",
            Self::Unknown => "unknown",
        }
    }

    pub const fn is_text(self) -> bool {
        matches!(self, Self::Text)
    }

    pub const fn is_unknown(self) -> bool {
        matches!(self, Self::Unknown)
    }
}

impl fmt::Display for MaterialType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_type_uses_stable_strings() {
        assert_eq!(
            serde_json::to_string(&MaterialType::Text).unwrap(),
            "\"text\""
        );
        assert_eq!(
            serde_json::to_string(&MaterialType::Image).unwrap(),
            "\"image\""
        );
    }

    #[test]
    fn unknown_material_type_falls_back_to_unknown() {
        let material: MaterialType = serde_json::from_str("\"plugin.custom\"").unwrap();
        assert_eq!(material, MaterialType::Unknown);
    }
}

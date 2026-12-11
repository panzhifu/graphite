use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NodeFlags {
    pub locked: bool,
    pub hidden: bool,
    pub deletable: bool,
    pub resizable: bool,
}

impl Default for NodeFlags {
    fn default() -> Self {
        Self {
            locked: false,
            hidden: false,
            deletable: true,
            resizable: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_flags_allow_normal_editing() {
        let flags = NodeFlags::default();
        assert!(!flags.locked);
        assert!(!flags.hidden);
        assert!(flags.deletable);
        assert!(flags.resizable);
    }
}

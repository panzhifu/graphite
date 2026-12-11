use std::fmt;

use serde::{Deserialize, Serialize};

use crate::ConnectionSide;

pub const DEFAULT_INPUT_PORT: &str = "in";
pub const DEFAULT_OUTPUT_PORT: &str = "out";

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PortId(String);

impl PortId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn input() -> Self {
        Self::new(DEFAULT_INPUT_PORT)
    }

    pub fn output() -> Self {
        Self::new(DEFAULT_OUTPUT_PORT)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for PortId {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for PortId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl fmt::Display for PortId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PortDirection {
    Input,
    Output,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PortDataType {
    Any,
    Text,
    Number,
    Boolean,
    Asset,
    Custom(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Port {
    pub id: PortId,
    pub name: String,
    pub direction: PortDirection,
    pub data_type: PortDataType,
    #[serde(default)]
    pub side: ConnectionSide,
}

impl Port {
    pub fn new(
        id: impl Into<PortId>,
        name: impl Into<String>,
        direction: PortDirection,
        data_type: PortDataType,
        side: ConnectionSide,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            direction,
            data_type,
            side,
        }
    }

    pub fn input(id: impl Into<PortId>, name: impl Into<String>) -> Self {
        Self::new(
            id,
            name,
            PortDirection::Input,
            PortDataType::Any,
            ConnectionSide::Auto,
        )
    }

    pub fn output(id: impl Into<PortId>, name: impl Into<String>) -> Self {
        Self::new(
            id,
            name,
            PortDirection::Output,
            PortDataType::Any,
            ConnectionSide::Auto,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_ports_are_stable() {
        assert_eq!(PortId::input().as_str(), "in");
        assert_eq!(PortId::output().as_str(), "out");
    }
}

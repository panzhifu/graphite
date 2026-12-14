//! Dataflow values carried between node ports.
//!
//! `DataValue` and `PortValues` live in the document core because they are
//! part of command payloads: writing a port value must go through the same
//! command, ABAC, event and undo path as every other document edit. Scheduling
//! and evaluation belong to the `pg-dataflow` crate, not here.

use std::collections::BTreeMap;

use pg_geometry::Fixed;
use serde::{Deserialize, Serialize};

/// A value that can travel through a port connection.
///
/// `Fixed` is used for floating-point data so repeated executions produce
/// byte-identical results across machines.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum DataValue {
    Null,
    Bool(bool),
    Int(i64),
    Number(Fixed),
    Str(String),
    Bytes(Vec<u8>),
    List(Vec<DataValue>),
    Map(BTreeMap<String, DataValue>),
}

impl DataValue {
    /// Stable type name used for compatibility checks against `Port::data_type`.
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Bool(_) => "bool",
            Self::Int(_) => "int",
            Self::Number(_) => "number",
            Self::Str(_) => "string",
            Self::Bytes(_) => "bytes",
            Self::List(_) => "list",
            Self::Map(_) => "map",
        }
    }

    /// Parse a port's `default_value` string into a typed value.
    ///
    /// An empty string is `Null`. Recognized type names are `bool`, `int`,
    /// `number`, `string` and `bytes`; unknown types keep the raw string so no
    /// user data is silently discarded.
    pub fn parse(default: &str, data_type: &str) -> Self {
        let trimmed = default.trim();
        if trimmed.is_empty() {
            return Self::Null;
        }
        match data_type {
            "bool" => Self::Bool(trimmed.eq_ignore_ascii_case("true")),
            "int" => trimmed
                .parse::<i64>()
                .map(Self::Int)
                .unwrap_or_else(|_| Self::Str(default.into())),
            "number" => Fixed::from_f64(trimmed.parse::<f64>().unwrap_or(0.0)).into(),
            "bytes" => Self::Bytes(trimmed.as_bytes().to_vec()),
            _ => Self::Str(default.into()),
        }
    }

    /// Whether this value satisfies a port type declaration. `"*"` accepts any
    /// value; concrete names must match exactly.
    pub fn matches_type(&self, data_type: &str) -> bool {
        data_type == "*" || data_type == self.type_name()
    }
}

impl From<Fixed> for DataValue {
    fn from(value: Fixed) -> Self {
        Self::Number(value)
    }
}

/// Port-name-keyed values. `BTreeMap` makes serialization deterministic.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PortValues(BTreeMap<String, DataValue>);

impl PortValues {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, port: impl Into<String>, value: DataValue) {
        self.0.insert(port.into(), value);
    }

    pub fn get(&self, port: &str) -> Option<&DataValue> {
        self.0.get(port)
    }

    pub fn remove(&mut self, port: &str) -> Option<DataValue> {
        self.0.remove(port)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &DataValue)> {
        self.0.iter().map(|(key, value)| (key.as_str(), value))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl FromIterator<(String, DataValue)> for PortValues {
    fn from_iter<T: IntoIterator<Item = (String, DataValue)>>(iter: T) -> Self {
        Self(iter.into_iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_uses_port_type_for_default_values() {
        assert_eq!(DataValue::parse("true", "bool"), DataValue::Bool(true));
        assert_eq!(DataValue::parse("42", "int"), DataValue::Int(42));
        assert_eq!(
            DataValue::parse("1.5", "number"),
            DataValue::Number(Fixed::from_f64(1.5))
        );
        assert_eq!(DataValue::parse("", "*"), DataValue::Null);
        assert_eq!(DataValue::parse("abc", "int"), DataValue::Str("abc".into()));
    }

    #[test]
    fn port_values_serialize_in_sorted_order() {
        let mut values = PortValues::new();
        values.insert("b", DataValue::Int(2));
        values.insert("a", DataValue::Int(1));
        let bytes = bincode::serialize(&values).unwrap();
        let restored: PortValues = bincode::deserialize(&bytes).unwrap();
        assert_eq!(restored, values);
        assert_eq!(restored.iter().next().unwrap().0, "a");
    }

    #[test]
    fn type_checks_accept_wildcard_and_reject_mismatch() {
        let value = DataValue::Str("hello".into());
        assert!(value.matches_type("*"));
        assert!(value.matches_type("string"));
        assert!(!value.matches_type("int"));
    }
}

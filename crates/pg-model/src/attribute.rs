use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AttrValue {
    Bool(bool),
    Int(i64),
    Str(String),
    Ports(Vec<crate::Port>),
    PortPair(crate::PortPair),
    /// Values produced by dataflow execution, keyed by port name.
    PortValues(crate::PortValues),
}

impl AttrValue {
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            Self::Int(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(value) => Some(value),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Attributes(BTreeMap<String, AttrValue>);

impl FromIterator<(String, AttrValue)> for Attributes {
    fn from_iter<T: IntoIterator<Item = (String, AttrValue)>>(iter: T) -> Self {
        let mut result = Self::new();
        for (key, value) in iter {
            result.insert(key, value);
        }
        result
    }
}

impl Attributes {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, key: impl Into<String>, value: AttrValue) {
        self.0.insert(key.into(), value);
    }

    pub fn get(&self, key: &str) -> Option<&AttrValue> {
        self.0.get(key)
    }

    pub fn remove(&mut self, key: &str) -> Option<AttrValue> {
        self.0.remove(key)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &AttrValue)> {
        self.0.iter().map(|(key, value)| (key.as_str(), value))
    }

    /// Merge another set of attributes into this one, other values win.
    pub fn merge(&mut self, other: &Self) {
        for (key, value) in &other.0 {
            self.0.insert(key.clone(), value.clone());
        }
    }

    /// Merge inherited attributes with local overrides winning.
    pub fn merged_with(&self, inherited: &Self) -> Self {
        let mut result = inherited.clone();
        for (key, value) in &self.0 {
            result.0.insert(key.clone(), value.clone());
        }
        result
    }

    pub fn satisfied_by(&self, expected: &Attributes) -> bool {
        expected
            .0
            .iter()
            .all(|(key, value)| self.0.get(key) == Some(value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_attributes_override_inherited() {
        let mut inherited = Attributes::new();
        inherited.insert("sensitivity", AttrValue::Str("internal".into()));
        inherited.insert("team", AttrValue::Str("design".into()));

        let mut local = Attributes::new();
        local.insert("sensitivity", AttrValue::Str("public".into()));

        let merged = local.merged_with(&inherited);
        assert_eq!(
            merged.get("sensitivity"),
            Some(&AttrValue::Str("public".into()))
        );
        assert_eq!(merged.get("team"), Some(&AttrValue::Str("design".into())));
    }
}

//! Versioned JSON payloads stored as node attributes.

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::KindId;

/// Encode a payload as a node attribute JSON string.
pub fn to_attr_json<T: Serialize>(value: &T) -> Result<String, serde_json::Error> {
    serde_json::to_string(value)
}

/// Decode a payload from a node attribute JSON string.
pub fn from_attr_json<'a, T: Deserialize<'a>>(input: &'a str) -> Result<T, serde_json::Error> {
    serde_json::from_str(input)
}

/// A versioned payload stored as JSON in a node attribute.
///
/// Implementors supply the constants and the current schema version; the
/// provided methods unify encoding, decoding and the version check.
pub trait NodePayload: Serialize + DeserializeOwned + Sized {
    /// Stable node kind this payload belongs to.
    const KIND: KindId;
    /// Attribute key holding the payload as a JSON string.
    const KEY: &'static str;
    /// Current schema version of the payload.
    const VERSION: u32;

    /// The payload's own schema version field.
    ///
    /// Named `schema_version` on most payloads; `CompositeBlocks` uses
    /// `version`, so this is a method rather than a field assumption.
    fn schema_version(&self) -> u32;

    /// Whether the payload's schema version matches [`Self::VERSION`].
    fn version_ok(&self) -> bool {
        self.schema_version() == Self::VERSION
    }

    /// Encode the payload as a node-attribute JSON string.
    fn encode(&self) -> Result<String, serde_json::Error> {
        crate::to_attr_json(self)
    }

    /// Decode the payload from a node-attribute JSON string.
    fn decode(input: &str) -> Result<Self, serde_json::Error> {
        crate::from_attr_json(input)
    }
}

impl crate::PluginRegistry {
    /// Only expose a typed editor when it can round-trip the original payload.
    pub fn editable_payload<P: NodePayload>(&self, node: &crate::Node) -> Option<P> {
        if node.kind != P::KIND || !self.recognizes_kind(node.kind) {
            return None;
        }
        let raw = node.attributes.get(P::KEY)?.as_str()?;
        let payload = P::decode(raw).ok()?;
        if !payload.version_ok() {
            return None;
        }
        let original: serde_json::Value = from_attr_json(raw).ok()?;
        let encoded: serde_json::Value = from_attr_json(&payload.encode().ok()?).ok()?;
        (original == encoded).then_some(payload)
    }
}

use std::collections::BTreeMap;

use pg_error::{AppError, AppResult, ErrorCode};
use serde::{Deserialize, Serialize};

use crate::{AttrValue, Attributes, KindId, Revision};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ComponentId(uuid::Uuid);

impl ComponentId {
    pub fn new() -> Self {
        Self(uuid::Uuid::now_v7())
    }

    pub fn from_u128(value: u128) -> Self {
        Self(uuid::Uuid::from_u128(value))
    }

    pub fn get(self) -> uuid::Uuid {
        self.0
    }
}

impl Default for ComponentId {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FieldType {
    Bool,
    Int,
    Str,
    AssetRef,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldDef {
    pub name: String,
    pub field_type: FieldType,
    pub required: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentSchema {
    pub id: ComponentId,
    pub kind: KindId,
    pub version: u32,
    pub fields: Vec<FieldDef>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentStore {
    schemas: BTreeMap<u128, ComponentSchema>,
    #[serde(with = "value_map")]
    values: BTreeMap<(u128, u128), Attributes>,
}

/// JSON object keys must be strings; a `(node, component)` tuple is not.
mod value_map {
    use super::*;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S>(
        values: &BTreeMap<(u128, u128), Attributes>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let entries: Vec<(&(u128, u128), &Attributes)> = values.iter().collect();
        entries.serialize(serializer)
    }

    pub fn deserialize<'de, D>(
        deserializer: D,
    ) -> Result<BTreeMap<(u128, u128), Attributes>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let entries: Vec<((u128, u128), Attributes)> = Vec::deserialize(deserializer)?;
        Ok(entries.into_iter().collect())
    }
}

impl ComponentStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, schema: ComponentSchema) -> AppResult<()> {
        let key = schema.id.get().as_u128();
        match self.schemas.get(&key) {
            Some(existing) if existing.version > schema.version => Err(AppError::new(
                ErrorCode::InvalidArgument,
                "cannot register an older schema version",
            )
            .with_field("component", format!("{:?}", schema.id))
            .with_field("existing_version", existing.version.to_string())
            .with_field("schema_version", schema.version.to_string())),
            _ => {
                self.schemas.insert(key, schema);
                Ok(())
            }
        }
    }

    pub fn schema(&self, id: ComponentId) -> Option<&ComponentSchema> {
        self.schemas.get(&id.get().as_u128())
    }

    pub fn set(
        &mut self,
        node: crate::NodeId,
        component: ComponentId,
        values: Attributes,
    ) -> AppResult<()> {
        self.validate_values(component, &values)?;
        self.values
            .insert((node.get().as_u128(), component.get().as_u128()), values);
        Ok(())
    }

    pub(crate) fn validate_values(
        &self,
        component: ComponentId,
        values: &Attributes,
    ) -> AppResult<()> {
        let schema = self.schema(component).ok_or_else(|| {
            AppError::new(ErrorCode::InvalidArgument, "unregistered component")
                .with_field("component", format!("{component:?}"))
        })?;
        for field in &schema.fields {
            let value = values.get(&field.name);
            match (field.required, value) {
                (true, None) => {
                    return Err(AppError::new(
                        ErrorCode::InvalidArgument,
                        format!("missing required field {}", field.name),
                    )
                    .with_field("field", field.name.clone()));
                }
                (_, Some(actual)) if !type_matches(&field.field_type, actual) => {
                    return Err(AppError::new(
                        ErrorCode::InvalidArgument,
                        format!("wrong type for field {}", field.name),
                    )
                    .with_field("field", field.name.clone()));
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn get(&self, node: crate::NodeId, component: ComponentId) -> Option<&Attributes> {
        self.values
            .get(&(node.get().as_u128(), component.get().as_u128()))
    }

    pub(crate) fn has_unregistered_component(&self, node: crate::NodeId) -> bool {
        let key = node.get().as_u128();
        self.values
            .range((key, 0)..=(key, u128::MAX))
            .any(|((_, id), _)| !self.schemas.contains_key(id))
    }

    /// All component values attached to a node, with their schemas. Used by
    /// the render layer to build a read-only node view for plugins.
    pub fn components_for_node(&self, node: crate::NodeId) -> Vec<(ComponentSchema, Attributes)> {
        let node_key = node.get().as_u128();
        let mut result = Vec::new();
        for ((holder, component), values) in &self.values {
            if *holder != node_key {
                continue;
            }
            let id = ComponentId::from_u128(*component);
            if let Some(schema) = self.schema(id) {
                result.push((schema.clone(), values.clone()));
            }
        }
        result.sort_by_key(|(schema, _)| schema.id.get().as_u128());
        result
    }

    pub fn remove(&mut self, node: crate::NodeId, component: ComponentId) {
        self.values
            .remove(&(node.get().as_u128(), component.get().as_u128()));
    }

    pub fn remove_node(&mut self, node: crate::NodeId) {
        let key = node.get().as_u128();
        self.values.retain(|(node_key, _), _| *node_key != key);
    }

    pub fn query(&self, component: ComponentId, filter: &Attributes) -> Vec<crate::NodeId> {
        let component_key = component.get().as_u128();
        let mut result: Vec<crate::NodeId> = self
            .values
            .iter()
            .filter(|((_, comp), values)| *comp == component_key && values.satisfied_by(filter))
            .map(|((node, _), _)| crate::NodeId::from_u128(*node))
            .collect();
        result.sort();
        result
    }

    pub fn schemas(&self) -> impl Iterator<Item = &ComponentSchema> {
        self.schemas.values()
    }
}

fn type_matches(expected: &FieldType, value: &AttrValue) -> bool {
    matches!(
        (expected, value),
        (FieldType::Bool, AttrValue::Bool(_))
            | (FieldType::Int, AttrValue::Int(_))
            | (FieldType::Str | FieldType::AssetRef, AttrValue::Str(_))
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetRef {
    pub hash: String,
    pub mime: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetStore {
    blobs: BTreeMap<String, Vec<u8>>,
    /// MIME recorded at insertion, keyed by hash. Optional for old snapshots.
    #[serde(default)]
    mimes: BTreeMap<String, String>,
}

impl AssetStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn put(&mut self, mime: impl Into<String>, bytes: &[u8]) -> AssetRef {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(bytes);
        let hash = digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let mime = mime.into();
        self.blobs
            .entry(hash.clone())
            .or_insert_with(|| bytes.to_vec());
        self.mimes
            .entry(hash.clone())
            .or_insert_with(|| mime.clone());
        AssetRef { hash, mime }
    }

    pub fn get(&self, reference: &AssetRef) -> Option<&[u8]> {
        self.blobs.get(&reference.hash).map(Vec::as_slice)
    }

    /// Look up raw bytes by hash alone. Render descriptors carry only a hash,
    /// so the canvas painter uses this when the MIME is supplied separately.
    pub fn get_by_hash(&self, hash: &str) -> Option<&[u8]> {
        self.blobs.get(hash).map(Vec::as_slice)
    }

    pub fn contains(&self, hash: &str) -> bool {
        self.blobs.contains_key(hash)
    }

    /// All content hashes in stable order, for resource browsers.
    pub fn hashes(&self) -> Vec<String> {
        self.blobs.keys().cloned().collect()
    }

    /// MIME recorded at insertion, if available.
    pub fn mime_of(&self, hash: &str) -> Option<&str> {
        self.mimes.get(hash).map(String::as_str)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionBlob {
    pub data: Vec<u8>,
    pub revision: Revision,
    pub schema_version: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_store_deduplicates_by_content() {
        let mut store = AssetStore::new();
        let first = store.put("image/png", b"abc");
        let second = store.put("image/png", b"abc");
        assert_eq!(first, second);
        assert_eq!(store.get(&first), Some(b"abc".as_slice()));
        assert_eq!(store.get_by_hash(&first.hash), Some(b"abc".as_slice()));
        assert_eq!(store.get_by_hash("missing"), None);
        assert_eq!(store.mime_of(&first.hash), Some("image/png"));
        assert_eq!(store.hashes(), vec![first.hash.clone()]);
    }

    #[test]
    fn asset_store_accepts_snapshots_without_mime_metadata() {
        let store: AssetStore =
            serde_json::from_str(r#"{"blobs":{"abc":[97,98,99]}}"#).expect("old store");
        assert_eq!(store.get_by_hash("abc"), Some(b"abc".as_slice()));
        assert_eq!(store.mime_of("abc"), None);
    }

    #[test]
    fn component_store_validates_schema() {
        let id = ComponentId::from_u128(1);
        let mut store = ComponentStore::new();
        store
            .register(ComponentSchema {
                id,
                kind: KindId::from_u128(9),
                version: 1,
                fields: vec![FieldDef {
                    name: "label".into(),
                    field_type: FieldType::Str,
                    required: true,
                }],
            })
            .unwrap();

        let node = crate::NodeId::from_u128(4);
        let mut attrs = Attributes::new();
        attrs.insert("label", AttrValue::Str("Hello".into()));
        assert!(store.set(node, id, attrs).is_ok());
        assert_eq!(
            store.get(node, id).unwrap().get("label").unwrap().as_str(),
            Some("Hello")
        );
    }
}

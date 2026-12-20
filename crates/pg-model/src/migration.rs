use std::collections::BTreeMap;

use pg_error::{AppError, AppResult, ErrorCode};
use serde::{Deserialize, Serialize};

use crate::{Attributes, ComponentId, ComponentStore};

/// One explicit, deterministic schema migration step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Migration {
    pub component: ComponentId,
    pub from_version: u32,
    pub to_version: u32,
}

#[derive(Clone, Copy)]
pub struct MigrationFn {
    pub from_version: u32,
    pub to_version: u32,
    pub apply: fn(&Attributes) -> AppResult<Attributes>,
}

/// Registry of migration functions supplied by the host / plugins.
///
/// Functions are not serialized: migrations are code, not document data.
#[derive(Default)]
pub struct MigrationRegistry {
    migrations: Vec<MigrationFn>,
}

impl MigrationRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, migration: MigrationFn) {
        self.migrations.push(migration);
    }

    /// Walk the shortest explicit chain from `from_version` to `target_version`.
    pub fn migrate(
        &self,
        component: ComponentId,
        from_version: u32,
        target_version: u32,
        values: &Attributes,
    ) -> AppResult<Attributes> {
        if from_version == target_version {
            return Ok(values.clone());
        }
        let mut current_version = from_version;
        let mut current = values.clone();
        for _ in 0..=self.migrations.len() {
            if current_version == target_version {
                return Ok(current);
            }
            let step = self
                .migrations
                .iter()
                .find(|migration| migration.from_version == current_version);
            match step {
                Some(step) if step.to_version <= target_version => {
                    current = (step.apply)(&current)?;
                    current_version = step.to_version;
                }
                _ => {
                    return Err(AppError::new(
                        ErrorCode::ProjectVersionUnsupported,
                        format!(
                            "no migration from version {current_version} for component {component:?}"
                        ),
                    )
                    .with_field("component", format!("{component:?}"))
                    .with_field("from_version", current_version.to_string())
                    .with_field("target_version", target_version.to_string()));
                }
            }
        }
        Err(AppError::new(
            ErrorCode::ProjectVersionUnsupported,
            format!("migration chain too long or cyclic for component {component:?}"),
        )
        .with_field("component", format!("{component:?}")))
    }

    /// Upgrade every stored value of a component to the schema version
    /// currently registered in `store`. `versions` records the version each
    /// value was written with.
    pub fn migrate_store(
        &self,
        store: &mut ComponentStore,
        versions: &BTreeMap<(u128, u128), u32>,
    ) -> AppResult<()> {
        let targets: Vec<(u128, u128, u32, u32)> = versions
            .iter()
            .filter_map(|((node, component), from)| {
                store
                    .schema(ComponentId::from_u128(*component))
                    .filter(|schema| *from < schema.version)
                    .map(|schema| (*node, *component, *from, schema.version))
            })
            .collect();

        for (node, component, from, target) in targets {
            let component_id = ComponentId::from_u128(component);
            let old = store
                .get(crate::NodeId::from_u128(node), component_id)
                .cloned()
                .ok_or_else(|| {
                    AppError::new(
                        ErrorCode::ProjectCorrupted,
                        "missing component value during migration",
                    )
                    .with_field("component", format!("{component_id:?}"))
                })?;
            let upgraded = self.migrate(component_id, from, target, &old)?;
            store.set(crate::NodeId::from_u128(node), component_id, upgraded)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AttrValue, ComponentId, FieldDef, FieldType, KindId, NodeId};
    use std::collections::BTreeMap;

    fn add_text_field(values: &Attributes) -> AppResult<Attributes> {
        let mut result = values.clone();
        if result.get("text").is_none() {
            result.insert("text", AttrValue::Str(String::new()));
        }
        Ok(result)
    }

    fn upgrade_text(values: &Attributes) -> AppResult<Attributes> {
        let mut result = values.clone();
        if let Some(old) = result.remove("text") {
            let text = old.as_str().unwrap_or("").to_string();
            result.insert("body", AttrValue::Str(text));
        }
        Ok(result)
    }

    #[test]
    fn migrates_through_explicit_chain() {
        let component = ComponentId::from_u128(1);
        let mut registry = MigrationRegistry::new();
        registry.register(MigrationFn {
            from_version: 1,
            to_version: 2,
            apply: add_text_field,
        });
        registry.register(MigrationFn {
            from_version: 2,
            to_version: 3,
            apply: upgrade_text,
        });

        let mut values = Attributes::new();
        values.insert("x", AttrValue::Int(1));
        let migrated = registry.migrate(component, 1, 3, &values).unwrap();
        assert_eq!(migrated.get("body"), Some(&AttrValue::Str(String::new())));
        assert!(migrated.get("text").is_none());
    }

    #[test]
    fn missing_migration_step_is_an_error() {
        let component = ComponentId::from_u128(1);
        let registry = MigrationRegistry::new();
        let values = Attributes::new();
        assert!(registry.migrate(component, 1, 2, &values).is_err());
    }

    #[test]
    fn migrate_store_upgrades_registered_values() {
        let component = ComponentId::from_u128(1);
        let mut store = ComponentStore::new();
        store
            .register(crate::ComponentSchema {
                id: component,
                kind: KindId::from_u128(1),
                version: 1,
                fields: vec![FieldDef {
                    name: "text".into(),
                    field_type: FieldType::Str,
                    required: true,
                }],
            })
            .unwrap();

        let mut old = Attributes::new();
        old.insert("text", AttrValue::Str("hello".into()));
        store.set(NodeId::from_u128(9), component, old).unwrap();

        store
            .register(crate::ComponentSchema {
                id: component,
                kind: KindId::from_u128(1),
                version: 2,
                fields: vec![FieldDef {
                    name: "body".into(),
                    field_type: FieldType::Str,
                    required: true,
                }],
            })
            .unwrap();

        let mut registry = MigrationRegistry::new();
        registry.register(MigrationFn {
            from_version: 1,
            to_version: 2,
            apply: upgrade_text,
        });
        let mut versions = BTreeMap::new();
        versions.insert((9u128, component.get().as_u128()), 1u32);

        registry.migrate_store(&mut store, &versions).unwrap();
        let upgraded = store.get(NodeId::from_u128(9), component).unwrap();
        assert_eq!(upgraded.get("body"), Some(&AttrValue::Str("hello".into())));
    }
}

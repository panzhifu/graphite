//! Pluggable node executors.

use std::collections::BTreeMap;

use pg_model::{DataValue, KindId, NodeId, PortValues};

use crate::error::ExecutionError;

/// Read-only inputs handed to an executor. The executor never touches the
/// document; it only returns output values.
#[derive(Debug, Clone)]
pub struct ExecutionContext<'a> {
    pub node: NodeId,
    pub kind: KindId,
    pub inputs: &'a PortValues,
}

/// A pure function from input port values to output port values.
pub trait NodeExecutor: Send + Sync {
    fn execute(&self, context: &ExecutionContext<'_>) -> Result<PortValues, String>;
}

/// Default executor: copies every input value to every output port. Useful for
/// unwired graphs and tests; real plugins should register their own executor.
pub struct PassthroughExecutor;

impl NodeExecutor for PassthroughExecutor {
    fn execute(&self, context: &ExecutionContext<'_>) -> Result<PortValues, String> {
        let mut outputs = PortValues::new();
        let mut inputs: Vec<(&str, &DataValue)> = context.inputs.iter().collect();
        inputs.sort_by(|a, b| a.0.cmp(b.0));
        for (name, value) in inputs {
            outputs.insert(name, value.clone());
        }
        Ok(outputs)
    }
}

/// Kind-id-keyed executor registry. Registration is idempotent only for the
/// same kind with a different executor it is rejected, which prevents a plugin
/// from silently shadowing another plugin's semantics.
#[derive(Default)]
pub struct ExecutorRegistry {
    executors: BTreeMap<u128, Box<dyn NodeExecutor>>,
}

impl ExecutorRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(
        &mut self,
        kind: KindId,
        executor: Box<dyn NodeExecutor>,
    ) -> Result<(), ExecutionError> {
        let key = kind.get().as_u128();
        if self.executors.contains_key(&key) {
            return Err(ExecutionError::DuplicateExecutor(kind));
        }
        self.executors.insert(key, executor);
        Ok(())
    }

    pub fn get(&self, kind: KindId) -> Option<&dyn NodeExecutor> {
        self.executors
            .get(&kind.get().as_u128())
            .map(|executor| executor.as_ref())
    }

    pub fn contains(&self, kind: KindId) -> bool {
        self.get(kind).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_registration_is_rejected() {
        let mut registry = ExecutorRegistry::new();
        let kind = KindId::from_u128(1);
        registry
            .register(kind, Box::new(PassthroughExecutor))
            .unwrap();
        assert_eq!(
            registry.register(kind, Box::new(PassthroughExecutor)),
            Err(ExecutionError::DuplicateExecutor(kind))
        );
    }

    #[test]
    fn passthrough_copies_inputs_to_outputs() {
        let mut inputs = PortValues::new();
        inputs.insert("in", DataValue::Int(3));
        let context = ExecutionContext {
            node: NodeId::from_u128(1),
            kind: KindId::from_u128(1),
            inputs: &inputs,
        };
        let outputs = PassthroughExecutor.execute(&context).unwrap();
        assert_eq!(outputs.get("in"), Some(&DataValue::Int(3)));
    }
}

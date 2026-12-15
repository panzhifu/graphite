//! Snapshot built-in inputs, evaluate synchronously, commit one undoable edit.
use super::NodeKindRegistry;
use crate::app_state::AppState;
use pg_dataflow::{
    DataflowEngine, ExecutionContext, ExecutionMode, ExecutorRegistry, NodeExecutor,
};
use pg_model::{AttrValue, DataValue, Document, NodeId, PortDirection, PortValues};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy)]
pub(super) enum Behavior {
    Relay,
    Text,
    Asset,
    Note,
}

#[derive(Default)]
struct Builtin(BTreeMap<NodeId, (DataValue, Vec<String>, Vec<String>)>);

impl NodeExecutor for Builtin {
    fn execute(&self, context: &ExecutionContext<'_>) -> Result<PortValues, String> {
        let (local, outputs, required) = self.0.get(&context.node).ok_or("Unknown node")?;
        for key in required {
            if matches!(context.inputs.get(key), None | Some(DataValue::Null)) {
                return Err(format!("Missing input: {key}"));
            }
        }
        let input = context
            .inputs
            .iter()
            .find(|(_, v)| **v != DataValue::Null)
            .map(|(_, v)| v)
            .unwrap_or(&DataValue::Null);
        let value = match local {
            DataValue::Null => input.clone(),
            other => other.clone(),
        };
        Ok(outputs
            .iter()
            .map(|name| (name.clone(), value.clone()))
            .collect())
    }
}

fn executors(document: &Document) -> Result<ExecutorRegistry, String> {
    let mut kinds = BTreeMap::<_, Builtin>::new();
    for (key, node) in document.nodes().iter() {
        let id = NodeId::from_u128(*key);
        let Some(entry) = NodeKindRegistry::entry(node.kind) else {
            continue;
        };
        let attr = |key: &str| {
            node.attributes
                .get(key)
                .and_then(AttrValue::as_str)
                .filter(|s| !s.is_empty())
                .map(|s| DataValue::Str(s.to_owned()))
                .unwrap_or(DataValue::Null)
        };
        let local = match entry.flow {
            Behavior::Relay => DataValue::Null,
            Behavior::Asset => attr("asset_hash"),
            Behavior::Text => {
                let text = document.text_of(id);
                if text.is_empty() {
                    attr("label")
                } else {
                    DataValue::Str(text)
                }
            }
            Behavior::Note => attr("note.body"),
        };
        let mut outputs = vec![];
        let mut required = vec![];
        for p in node.ports() {
            if p.direction == PortDirection::Output {
                outputs.push(p.id.clone());
            } else if p.required {
                required.push(p.id.clone());
            }
        }
        kinds
            .entry(node.kind)
            .or_default()
            .0
            .insert(id, (local, outputs, required));
    }
    let mut registry = ExecutorRegistry::new();
    for (kind, executor) in kinds {
        registry
            .register(kind, Box::new(executor))
            .map_err(|e| e.to_string())?;
    }
    Ok(registry)
}

fn describe(v: &DataValue) -> String {
    match v {
        DataValue::Null => "—".into(),
        DataValue::Int(x) => x.to_string(),
        DataValue::Number(x) => x.to_f64().to_string(),
        DataValue::Bool(x) => x.to_string(),
        DataValue::Bytes(b) => format!("{} B", b.len()),
        DataValue::List(l) => format!("[{}]", l.len()),
        DataValue::Map(m) => format!("{{{}}}", m.len()),
        DataValue::Str(s) => s
            .chars()
            .take(48)
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect(),
    }
}

pub(crate) fn last_output(document: &Document, id: NodeId) -> Option<String> {
    let node = document.nodes().get(id)?;
    let values = node.port_values()?;
    let output = node
        .ports()
        .iter()
        .filter(|port| port.direction == PortDirection::Output)
        .find_map(|port| {
            values
                .get(&port.id)
                .filter(|value| **value != DataValue::Null)
        });
    let value = output.map(describe).unwrap_or_else(|| "—".into());
    Some(
        if crate::i18n::current() == crate::i18n::Language::Chinese {
            format!("上次输出 · {value}")
        } else {
            format!("Last output · {value}")
        },
    )
}

impl AppState {
    pub fn run_flow(&mut self, selected_only: bool) -> Result<String, String> {
        let zh = crate::i18n::current() == crate::i18n::Language::Chinese;
        let selected: BTreeSet<_> = self.selection.ids().collect();
        if selected_only && selected.is_empty() {
            return Err(if zh {
                "请先选择要执行的节点"
            } else {
                "Select nodes to run"
            }
            .into());
        }
        if self.document.nodes().is_empty() {
            return Err(crate::i18n::ui().empty.into());
        }
        let registry = executors(&self.document)?;
        let engine = DataflowEngine::with_mode(ExecutionMode::Strict);
        let report = if selected_only {
            engine.execute_selected(&self.document, &registry, &selected)
        } else {
            engine.execute(&self.document, &registry)
        }
        .map_err(|e| match e {
            pg_dataflow::ExecutionError::Cycle(_) if zh => {
                "连线存在循环依赖，未写入结果".to_owned()
            }
            _ => e.to_string(),
        })?;
        let count = report.commands.len();
        let preview = report
            .order
            .iter()
            .rev()
            .filter(|id| !selected_only || selected.contains(id))
            .find_map(|id| {
                self.document
                    .nodes()
                    .get(*id)?
                    .ports()
                    .iter()
                    .filter(|p| p.direction == PortDirection::Output)
                    .find_map(|p| {
                        report
                            .values
                            .get(id)?
                            .get(&p.id)
                            .filter(|v| **v != DataValue::Null)
                            .map(describe)
                    })
            })
            .unwrap_or_else(|| "—".into());
        let commands: Vec<_> = report
            .commands
            .into_iter()
            .filter(|cmd| match cmd {
                pg_model::ResolvedCommand::SetAttribute {
                    target: pg_model::AttributeTarget::Node(id),
                    value: AttrValue::PortValues(values),
                    ..
                } => self.document.port_values(*id) != Some(values),
                _ => true,
            })
            .collect();
        if !commands.is_empty() {
            self.submit_payloads(commands);
            if let Some(reason) = &self.edit_error {
                return Err(reason.clone());
            }
        }
        Ok(if zh {
            format!("已执行 {count} 个节点 · {preview}")
        } else {
            format!("Executed {count} nodes · {preview}")
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        app_state::tests::test_state,
        node_registry::{RECT, TEXT},
    };
    use pg_model::{Connection, DataValue, EdgeId, Endpoint, KindId, Point2D, ResolvedCommand};
    #[test]
    fn selection_recomputes_source_and_undo_restores_output() {
        let mut s = test_state();
        assert!(s.run_flow(true).is_err());
        let a = s.create_kind_at(KindId::from_u128(TEXT), Point2D::ORIGIN);
        let b = s.create_kind_at(KindId::from_u128(RECT), Point2D::from_f64(210., 0.));
        s.set_node_text(a, "hello");
        s.submit_payload(ResolvedCommand::ConnectPorts {
            id: EdgeId::new(),
            kind: KindId::from_u128(1),
            connection: Connection {
                source: Endpoint::new(a, "out"),
                target: Endpoint::new(b, "in"),
            },
        });
        s.selection.select(b);
        assert!(s.run_flow(true).unwrap().contains("hello"));
        assert!(s.document.port_values(a).is_none());
        assert!(
            super::last_output(&s.document, b)
                .unwrap()
                .contains("hello")
        );
        assert_eq!(
            s.document.port_values(b).unwrap().get("out"),
            Some(&DataValue::Str("hello".into()))
        );
        assert!(s.undo());
        assert!(s.document.port_values(b).is_none());
        assert!(s.run_flow(false).is_ok());
        assert!(s.document.port_values(a).is_some());
        assert!(s.undo());
        assert!(s.document.port_values(a).is_none() && s.document.port_values(b).is_none());
    }
}

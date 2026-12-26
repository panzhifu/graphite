use pg_tool_api::{
    Decision, OperationError, OperationKind, OperationOutcome, OperationPhase, OperationRequest,
    OperationStatus, Principal, Receipt, ToolMetadata, ToolRisk, ToolRuntime, ToolSpec,
};
use serde_json::json;
use std::cell::Cell;

#[derive(Clone, Copy)]
enum Entry {
    Drag,
    Shortcut,
    Agent,
    Workflow,
}

impl Entry {
    fn principal(self) -> Principal {
        match self {
            Self::Drag | Self::Shortcut => Principal::User("editor".into()),
            Self::Agent => Principal::Agent("assistant".into()),
            Self::Workflow => Principal::Workflow("layout".into()),
        }
    }
    fn destination(self, x: i64) -> i64 {
        match self {
            Self::Shortcut => x + 20,
            _ => 30,
        }
    }
}

#[derive(Clone, Copy)]
struct Item {
    x: i64,
    y: i64,
    version: u64,
}

fn move_item(item: &Cell<Item>, request: &OperationRequest<'_>) -> OperationOutcome {
    let current = item.get();
    let Some(x) = request.arguments["x"].as_i64() else {
        return OperationOutcome::NotCommitted;
    };
    if request.target != "board-a/item" || Some(current.version) != request.expected_version {
        return OperationOutcome::NotCommitted;
    }
    let version = current.version + 1;
    item.set(Item {
        x,
        version,
        ..current
    });
    OperationOutcome::Committed(Some(Receipt {
        version,
        change_id: 1,
    }))
}

fn main() -> Result<(), OperationError> {
    let mut runtime = ToolRuntime::new().with_authorizer(|who: &Principal, spec, _| {
        spec.name == "item.move"
            && match who {
                Principal::User(id) => id == "editor",
                Principal::Agent(id) => id == "assistant",
                Principal::Workflow(id) => id == "layout",
                Principal::Plugin(_) => false,
            }
    });
    let spec = ToolSpec {
        name: "item.move".into(),
        description: "Move an item".into(),
        parameters: json!({"type":"object","required":["x"]}),
        risk: ToolRisk::Write,
    };
    assert!(runtime.register_operation(
        spec,
        ToolMetadata {
            version: 1,
            kind: OperationKind::Reversible
        },
        move_item
    ));
    for (id, entry) in [
        ("drag", Entry::Drag),
        ("shortcut", Entry::Shortcut),
        ("agent", Entry::Agent),
        ("workflow", Entry::Workflow),
    ] {
        let item = Cell::new(Item {
            x: 10,
            y: 20,
            version: 7,
        });
        let who = entry.principal();
        let args = json!({"x":entry.destination(item.get().x)});
        let request = OperationRequest {
            id,
            name: "item.move",
            version: 1,
            target: "board-a/item",
            expected_version: Some(7),
            arguments: &args,
            reversible_batch: false,
        };
        let mut writes = 0;
        for _ in 0..2 {
            let status = runtime.invoke_operation(
                &who,
                &request,
                |phase, caller, req, _| {
                    if caller != &who || req.target != "board-a/item" {
                        return Err(OperationError::Denied);
                    }
                    match phase {
                        OperationPhase::Confirm if req.id == id && req.arguments == &args => {
                            Ok(Decision::Confirmed)
                        }
                        OperationPhase::Commit
                            if req.expected_version != Some(item.get().version) =>
                        {
                            Err(OperationError::VersionConflict)
                        }
                        _ => Ok(Decision::Allow),
                    }
                },
                |operation, req| {
                    writes += 1;
                    operation(&item, req)
                },
            )?;
            assert_eq!(
                status,
                OperationStatus::Committed(Some(Receipt {
                    version: 8,
                    change_id: 1
                }))
            );
        }
        assert_eq!(
            (item.get().x, item.get().y, item.get().version, writes),
            (30, 20, 8, 1)
        );
        println!("{id}: v7 -> v8, writes = {writes}");
    }
    Ok(())
}

use pg_tool_api::{OperationKind, OperationRequest, ToolMetadata, ToolRisk, ToolSpec};
use serde_json::json;

#[test]
fn metadata_is_independent_of_the_legacy_descriptor_and_runtime() {
    let spec = ToolSpec {
        name: "records.count".into(),
        description: "count".into(),
        parameters: json!({}),
        risk: ToolRisk::ReadOnly,
        ..Default::default()
    };
    let meta = ToolMetadata {
        version: 2,
        kind: OperationKind::Query,
    };
    assert_eq!(
        serde_json::to_value(meta).unwrap(),
        json!({"version":2,"kind":"query"})
    );
    let wire = serde_json::to_value(&spec).unwrap();
    assert!(wire.get("version").is_none() && wire.get("kind").is_none());
    let request = OperationRequest {
        id: "count-1",
        name: &spec.name,
        version: meta.version,
        target: "records",
        expected_version: None,
        arguments: &json!({}),
        reversible_batch: false,
    };
    assert_eq!(request.version, 2);
}

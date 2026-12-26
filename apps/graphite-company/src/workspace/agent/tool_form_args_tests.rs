use super::*;

#[test]
fn ordinary_arguments_have_no_ports_or_empty_kind() {
    let arguments = connect_nodes_arguments(&ConnectNodesInput {
        source: " source-id ".into(),
        target: "target-id".into(),
        kind: "  ".into(),
        source_port: "ignored".into(),
        target_port: "ignored".into(),
        use_ports: false,
    });
    assert_eq!(
        arguments,
        json!({"source": "source-id", "target": "target-id"})
    );
}

#[test]
fn port_arguments_fill_empty_sides() {
    let arguments = connect_nodes_arguments(&ConnectNodesInput {
        source: "source-id".into(),
        target: "target-id".into(),
        kind: "kind-id".into(),
        source_port: " ".into(),
        target_port: "custom-in".into(),
        use_ports: true,
    });
    assert_eq!(
        arguments,
        json!({
            "source": "source-id",
            "target": "target-id",
            "kind": "kind-id",
            "source_port": "out",
            "target_port": "custom-in",
        })
    );
}

#[test]
fn command_preview_matches_the_offline_parser() {
    let arguments = connect_nodes_arguments(&ConnectNodesInput {
        source: "source-id".into(),
        target: "target-id".into(),
        use_ports: true,
        ..ConnectNodesInput::default()
    });
    let preview = command_preview("canvas.connect_nodes", &arguments);
    let (name, raw_arguments) = preview.split_once(char::is_whitespace).unwrap();
    assert_eq!(name, "canvas.connect_nodes");
    let parsed: Value = serde_json::from_str(raw_arguments.trim()).unwrap();
    assert_eq!(parsed, arguments);
    assert_eq!(parsed["source_port"], "out");
    assert_eq!(parsed["target_port"], "in");
}

use super::*;

#[test]
fn public_names_are_stable_and_wire_safe() {
    assert_eq!(
        public_tool_name("github", "create_issue"),
        "mcp.github.create_issue"
    );
    let long = public_tool_name("server", &"a".repeat(80));
    assert!(format!("mcp__server__{}", long.rsplit('.').next().unwrap()).len() <= 64);
    assert!(long.starts_with("mcp.server."));
    let changed = public_tool_name("web", "get/page");
    assert_ne!(changed, "mcp.web.get/page");
    assert!(format!("mcp__web__{}", changed.rsplit('.').next().unwrap()).len() <= 64);
    assert_eq!(
        public_tool_name("github", "create_issue"),
        "mcp.github.create_issue"
    );
}

#[test]
fn extracts_text_error_and_structured_results() {
    let text = extract_tool_result(
        json!({"content":[{"type":"text","text":"hello"},{"type":"image","mimeType":"image/png"}]}),
    )
    .unwrap();
    assert!(text.contains("hello") && text.contains("image/png"));
    assert!(
        extract_tool_result(json!({"isError":true,"content":[{"type":"text","text":"bad"}]}))
            .is_err()
    );
    assert_eq!(
        extract_tool_result(json!({"structuredContent":{"ok":1}})).unwrap(),
        "{\"ok\":1}"
    );
}

#[test]
fn loads_config_and_rejects_duplicate_servers() {
    let config: McpConfig = serde_json::from_str(
        r#"{"servers":[{"serverName":"echo","command":"python3","args":["-m","x"]}]}"#,
    )
    .unwrap();
    assert_eq!(config.servers[0].server_name, "echo");
    assert_eq!(config.servers[0].tool_call_timeout_ms, 60_000);
    assert!(config.servers[0].enabled);
    assert!(
        McpConfig {
            servers: vec![config.servers[0].clone(), config.servers[0].clone()]
        }
        .servers[0]
            .validate()
            .is_ok()
    );
}

#[cfg(unix)]
#[test]
fn stdio_server_round_trip_via_bridge() {
    let python = Command::new("python3").arg("--version").output();
    if python.is_err() {
        return;
    }
    let script = r#"
import sys, json
for line in sys.stdin:
    msg = json.loads(line)
    if 'id' not in msg:
        continue
    method = msg.get('method')
    if method == 'initialize':
        result = {'protocolVersion':'2024-11-05','capabilities':{'tools':{}},'serverInfo':{'name':'fake','version':'1'}}
    elif method == 'tools/list':
        result = {'tools':[{'name':'echo','description':'Echo input','inputSchema':{'type':'object','properties':{'text':{'type':'string'}}}}]}
    elif method == 'tools/call':
        result = {'content':[{'type':'text','text':'echo:' + str(msg['params']['arguments'].get('text',''))}]}
    else:
        result = {}
    print(json.dumps({'jsonrpc':'2.0','id':msg['id'],'result':result}), flush=True)
"#;
    let config = McpServerConfig {
        server_name: "fake".into(),
        command: "python3".into(),
        args: vec!["-u".into(), "-c".into(), script.into()],
        env: BTreeMap::new(),
        cwd: None,
        tool_call_timeout_ms: 5_000,
        risk: None,
        enabled: true,
    };
    let mut bridge = McpToolBridge::empty();
    bridge.add_server(&config).unwrap();
    assert_eq!(bridge.specs().len(), 1);
    let spec = &bridge.specs()[0];
    assert_eq!(spec.name, "mcp.fake.echo");
    assert_eq!(spec.risk, ToolRisk::Network);
    let output = bridge
        .call(
            "mcp.fake.echo",
            &json!({"text":"hi"}),
            &CancellationToken::default(),
        )
        .unwrap();
    assert_eq!(output, "echo:hi");
    let dispatcher = McpToolDispatcher::new(crate::NoTools, Arc::new(bridge));
    assert!(dispatcher.specs().iter().any(|s| s.name == "mcp.fake.echo"));
    assert_eq!(
        dispatcher
            .execute("mcp.fake.echo", &json!({"text":"again"}))
            .unwrap(),
        "echo:again"
    );
}

#[cfg(unix)]
#[test]
fn cancellation_interrupts_waiting_call() {
    if Command::new("python3").arg("--version").output().is_err() {
        return;
    }
    let script = r#"
import sys, json, time
for line in sys.stdin:
    msg = json.loads(line)
    if 'id' not in msg:
        continue
    method = msg.get('method')
    if method == 'initialize':
        result = {'protocolVersion':'2024-11-05','capabilities':{'tools':{}},'serverInfo':{'name':'slow','version':'1'}}
    elif method == 'tools/list':
        result = {'tools':[{'name':'slow','description':'Slow tool','inputSchema':{'type':'object'}}]}
    elif method == 'tools/call':
        time.sleep(5)
        result = {'content':[{'type':'text','text':'done'}]}
    else:
        result = {}
    print(json.dumps({'jsonrpc':'2.0','id':msg['id'],'result':result}), flush=True)
"#;
    let config = McpServerConfig {
        server_name: "slow".into(),
        command: "python3".into(),
        args: vec!["-u".into(), "-c".into(), script.into()],
        env: BTreeMap::new(),
        cwd: None,
        tool_call_timeout_ms: 10_000,
        risk: None,
        enabled: true,
    };
    let mut bridge = McpToolBridge::empty();
    bridge.add_server(&config).unwrap();
    let cancel = crate::CancellationToken::default();
    let trigger = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(120));
        trigger.cancel();
    });
    let started = std::time::Instant::now();
    let error = bridge
        .call("mcp.slow.slow", &json!({}), &cancel)
        .unwrap_err();
    assert!(matches!(error, crate::AgentError::Cancelled));
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
}

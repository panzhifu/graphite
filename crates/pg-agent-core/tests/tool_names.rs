use pg_agent_core::{
    AgentError, ContextBudget, DeepSeekAdapter, Message, ModelAction, ModelRequest,
    ModelStreamEvent, OpenAiCompatibleAdapter, Session, SessionEvent, SessionId, ToolCallId,
    ToolRisk, ToolSpec, compress_session,
};
use serde_json::{Value, json};
use std::collections::HashSet;

fn request(names: &[&str]) -> ModelRequest {
    let tools = names
        .iter()
        .map(|name| ToolSpec {
            name: (*name).into(),
            description: "test".into(),
            parameters: json!({}),
            risk: ToolRisk::ReadOnly,
            ..Default::default()
        })
        .collect();
    ModelRequest {
        messages: vec![],
        tools,
    }
}

fn bodies(req: &ModelRequest) -> [Value; 4] {
    [
        DeepSeekAdapter::build_request_body(req, "test"),
        OpenAiCompatibleAdapter::build_request_body(req, "test", false, None),
        DeepSeekAdapter::build_request_body_with_stream(req, "test", true),
        OpenAiCompatibleAdapter::build_request_body_with_stream(req, "test", true, true, None),
    ]
}

fn response(name: &str) -> String {
    json!({"choices":[{"message":{"tool_calls":[{"function":{"name":name,"arguments":"{}"}}]}}]})
        .to_string()
}
fn delta(index: usize, name: &str, arguments: &str) -> String {
    let data = json!({"choices":[{"delta":{"tool_calls":[{"index":index,"function":{"name":name,"arguments":arguments}}]}}]});
    format!("data: {data}\n\n")
}

#[test]
fn both_adapters_round_trip_namespaces_literal_separators_and_lookalikes() {
    let names = [
        "echo",
        "spawn_agent",
        "canvas.create_node",
        "canvas__create_node",
        "catalog.v1.find_item",
        "catalog__v1.find_item",
        "catalog.v1__find_item",
        "catalog__v1__find_item",
        "a_.b",
        "a._b",
        "a___b",
        "a.b",
        "a__b",
        "__a__b",
        "_",
        "__",
        "-a-B",
        "xcanvas.test",
        "__-d--",
        "a._.b",
    ];
    let req = request(&names);
    let mut seen = HashSet::new();
    let [first, rest @ ..] = bodies(&req);
    for body in rest {
        assert_eq!(body["tools"], first["tools"]);
    }
    for (i, local) in names.iter().enumerate() {
        let wire = first["tools"][i]["function"]["name"].as_str().unwrap();
        assert!(
            wire.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
            "{wire}"
        );
        assert!(seen.insert(wire), "duplicate {wire}");
        match *local {
            "echo" | "spawn_agent" | "-a-B" => assert_eq!(wire, *local),
            "canvas.create_node" => assert_eq!(wire, "canvas__create_node"),
            "catalog.v1.find_item" => assert_eq!(wire, "catalog__v1__find_item"),
            _ => {}
        }
        let body = response(wire);
        let expected = vec![ModelAction::ToolCall {
            name: (*local).into(),
            arguments: json!({}),
        }];
        for parsed in [
            DeepSeekAdapter::parse_response_body(&body),
            OpenAiCompatibleAdapter::parse_response_body(&body),
        ] {
            assert_eq!(parsed.unwrap().actions, expected);
        }
    }
}

#[test]
fn interleaved_split_names_decode_only_after_assembly_and_history_uses_the_same_mapping() {
    let names = [
        "group.one.lookup",
        "group__one__lookup",
        "group._one.lookup",
    ];
    let mut req = request(&names);
    let mut session = Session::new(SessionId::generate());
    for local in names {
        let id = ToolCallId::generate();
        session.append(SessionEvent::ToolCall {
            id: id.clone(),
            name: local.into(),
            arguments: json!({}),
        });
        session.append(SessionEvent::ToolResult {
            call_id: id,
            name: local.into(),
            output: "ok".into(),
            ok: true,
        });
    }
    let restored = Session::from_jsonl(&session.to_jsonl().unwrap()).unwrap();
    req.messages = compress_session(&restored, ContextBudget::default(), "system");
    let [body, rest @ ..] = bodies(&req);
    for other in rest {
        assert_eq!(body["messages"], other["messages"]);
    }
    let mut sse = String::new();
    let mut fragments = Vec::new();
    for (i, local) in names.iter().enumerate() {
        assert!(matches!(&req.messages[1+2*i],Message::ToolCall{name,..} if name==local));
        let wire = body["tools"][i]["function"]["name"].as_str().unwrap();
        assert_eq!(
            body["messages"][1 + 2 * i]["tool_calls"][0]["function"]["name"],
            wire
        );
        let (head, tail) = wire.split_at(wire.find('_').unwrap() + 1);
        sse.push_str(&delta(i, head, "{"));
        fragments.push(delta(i, tail, "}"));
    }
    for part in fragments.iter().rev() {
        sse.push_str(part);
    }
    sse.push_str("data: [DONE]\n\n");
    let mut events = vec![];
    let first = DeepSeekAdapter::parse_sse_stream(sse.as_bytes(), &mut |event| {
        events.push(event);
        Ok(())
    })
    .unwrap();
    let second =
        OpenAiCompatibleAdapter::parse_sse_stream(sse.as_bytes(), &mut |_| Ok(())).unwrap();
    assert_eq!(first, second);
    assert_eq!(
        first.actions,
        names.map(|name| ModelAction::ToolCall {
            name: name.into(),
            arguments: json!({})
        })
    );
    assert_eq!(events.last(), Some(&ModelStreamEvent::Done(first)));
}

#[test]
fn invalid_empty_and_oversized_names_are_never_truncated_or_sent() {
    let exact = "z".repeat(64);
    let req = request(&[&exact]);
    for body in bodies(&req) {
        assert_eq!(body["tools"][0]["function"]["name"], exact);
    }
    for name in [
        "",
        ".",
        ".a",
        "a.",
        "a..b",
        "with space",
        "x/y",
        "a:b",
        "图",
        "a\n",
        &"x".repeat(65),
        &format!("{}.x", "x".repeat(62)),
    ] {
        for body in bodies(&request(&[name])) {
            assert!(body.is_null(), "{name:?}");
        }
    }
    for body in bodies(&request(&["duplicate", "duplicate"])) {
        assert!(body.is_null());
    }
    let mut req = request(&["valid"]);
    req.messages.push(Message::ToolCall {
        id: ToolCallId::generate(),
        name: "bad name".into(),
        arguments: json!({}),
    });
    for body in bodies(&req) {
        assert!(body.is_null());
    }
}

#[test]
fn malformed_wire_names_do_not_produce_actions_or_a_done_event() {
    for name in [
        "",
        "a.b",
        "x/y",
        "a___b",
        "bad name",
        "__",
        "__echo",
        &"a".repeat(65),
    ] {
        let body = response(name);
        for result in [
            DeepSeekAdapter::parse_response_body(&body),
            OpenAiCompatibleAdapter::parse_response_body(&body),
        ] {
            assert!(
                matches!(result, Err(AgentError::InvalidEvent(_))),
                "{name:?}"
            );
        }
        let sse = delta(0, name, "{}");
        let mut observe = |event| {
            assert!(!matches!(event, ModelStreamEvent::Done(_)));
            Ok(())
        };
        assert!(DeepSeekAdapter::parse_sse_stream(sse.as_bytes(), &mut observe).is_err());
        assert!(OpenAiCompatibleAdapter::parse_sse_stream(sse.as_bytes(), &mut observe).is_err());
    }
}

#[test]
fn normal_and_streaming_transports_fail_before_opening_the_connection() {
    use pg_agent_core::{DeepSeekConfig, ModelAdapter, OpenAiCompatibleConfig};
    let deepseek = DeepSeekAdapter::new(DeepSeekConfig {
        base_url: "http://127.0.0.1:0".into(),
        ..DeepSeekConfig::new("offline")
    });
    let compatible = OpenAiCompatibleAdapter::new(OpenAiCompatibleConfig {
        base_url: "http://127.0.0.1:0".into(),
        model: "offline".into(),
        api_key: None,
        thinking_disabled: false,
        reasoning_effort: None,
    });
    let req = request(&["invalid name"]);
    for adapter in [&deepseek as &dyn ModelAdapter, &compatible] {
        assert!(matches!(
            adapter.complete(&req),
            Err(AgentError::InvalidArguments(_))
        ));
        assert!(matches!(
            adapter.complete_stream(&req, &mut |_| panic!("unexpected stream")),
            Err(AgentError::InvalidArguments(_))
        ));
    }
}

#[test]
fn encoded_limit_applies_to_the_whole_name_across_frames() {
    let namespace = format!("{}.x", "z".repeat(61));
    let escaped = format!("a__{}", "y".repeat(59));
    for local in [&namespace, &escaped] {
        let body = DeepSeekAdapter::try_build_request_body(&request(&[local]), "test", true, None)
            .unwrap();
        let wire = body["tools"][0]["function"]["name"].as_str().unwrap();
        assert_eq!(wire.len(), 64);
        let sse = delta(0, wire, "{") + &delta(0, "x", "}");
        assert!(DeepSeekAdapter::parse_sse_stream(sse.as_bytes(), &mut |_| Ok(())).is_err());
        assert!(
            OpenAiCompatibleAdapter::parse_sse_stream(sse.as_bytes(), &mut |_| Ok(())).is_err()
        );
        let response = OpenAiCompatibleAdapter::parse_response_body(&response(wire)).unwrap();
        assert!(matches!(&response.actions[0],ModelAction::ToolCall{name,..} if name==local));
    }
}

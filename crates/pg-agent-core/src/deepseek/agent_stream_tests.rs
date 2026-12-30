use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use crate::{
    AgentError, AgentResult, CancellationToken, DeepSeekAdapter, DeepSeekConfig, Message,
    ModelAction, ModelAdapter, ModelRequest, ModelResponse, ModelStreamEvent,
    OpenAiCompatibleAdapter, OpenAiCompatibleConfig, ToolRisk, ToolSpec,
};

fn deepseek(base_url: String) -> DeepSeekAdapter {
    DeepSeekAdapter::new(DeepSeekConfig {
        base_url,
        ..DeepSeekConfig::new("local-test-only")
    })
}

fn openai(base_url: String) -> OpenAiCompatibleAdapter {
    OpenAiCompatibleAdapter::new(OpenAiCompatibleConfig {
        base_url,
        model: "local-test".into(),
        api_key: None,
        thinking_disabled: true,
        reasoning_effort: None,
    })
}

fn delta(calls: Value) -> String {
    let chunk = json!({"choices": [{"delta": {"tool_calls": calls}}]});
    format!("data: {chunk}\n\n")
}

fn interleaved_calls() -> String {
    let first = delta(json!([
        {"index":1,"function":{"name":"spawn_","arguments":r#"{"name":"beta","prompt":"B"#}},
        {"index":0,"function":{"name":"spawn","arguments":r#"{"name":"alpha","prompt":"A"#}},
        {"index":3,"function":{"name":"send_","arguments":r#"{"agent":"alpha","message":"hi"#}},
        {"index":4,"function":{"name":"send_message","arguments":r#"{"agent":"beta","message":"bye"#}},
    ]));
    let second = delta(json!([
        {"index":0,"function":{"name":"_agent","arguments":"1\"}"}},
        {"index":3,"function":{"name":"message","arguments":"!\"}"}},
        {"index":1,"function":{"name":"agent","arguments":"2\"}"}},
        {"index":4,"function":{"arguments":"!\"}"}},
    ]));
    format!("{first}{second}data: [DONE]\n\n")
}

fn assert_calls<A: ModelAdapter + 'static>(make: fn(String) -> A) {
    let (result, events) = local_stream(make, &interleaved_calls(), |_, _, _| {});
    let response = result.unwrap();
    let expected = [
        ("spawn_agent", json!({"name":"alpha","prompt":"A1"})),
        ("spawn_agent", json!({"name":"beta","prompt":"B2"})),
        ("send_message", json!({"agent":"alpha","message":"hi!"})),
        ("send_message", json!({"agent":"beta","message":"bye!"})),
    ]
    .map(|(name, arguments)| ModelAction::ToolCall {
        name: name.into(),
        arguments,
    });
    assert_eq!(response.actions, expected);
    let indices: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            ModelStreamEvent::ToolCallDelta(delta) => Some(delta.index),
            _ => None,
        })
        .collect();
    assert_eq!(indices, [1, 0, 3, 4, 0, 3, 1, 4]);
    assert_eq!(events.len(), indices.len() + 1);
    assert_eq!(events.last(), Some(&ModelStreamEvent::Done(response)));
}

#[test]
fn deepseek_restores_interleaved_agent_calls() {
    assert_calls(deepseek);
}

#[test]
fn openai_compatible_restores_interleaved_agent_calls() {
    assert_calls(openai);
}

fn assert_cancel_in_frame(parse: super::HttpStreamParser) {
    let token = CancellationToken::default();
    let mut events = Vec::new();
    let outcome = parse(
        Box::new(std::io::Cursor::new(interleaved_calls())),
        &mut |event| {
            events.push(event);
            token.cancel();
            Ok(())
        },
        &token,
    );
    assert!(matches!(outcome, Err(AgentError::Cancelled)));
    assert!(matches!(
        events.as_slice(),
        [ModelStreamEvent::ToolCallDelta(_)]
    ));
}

#[test]
fn deepseek_stops_before_next_delta_in_same_frame() {
    assert_cancel_in_frame(DeepSeekAdapter::parse_sse_stream_with_cancel);
}

#[test]
fn openai_compatible_stops_before_next_delta_in_same_frame() {
    assert_cancel_in_frame(OpenAiCompatibleAdapter::parse_sse_stream_with_cancel);
}

const LIMIT: Duration = Duration::from_secs(5);

fn local_stream<A: ModelAdapter + 'static>(
    make: fn(String) -> A,
    sse: &str,
    after_write: impl FnOnce(
        &CancellationToken,
        &mpsc::Receiver<ModelStreamEvent>,
        &mpsc::Receiver<AgentResult<ModelResponse>>,
    ),
) -> (AgentResult<ModelResponse>, Vec<ModelStreamEvent>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let adapter = make(format!("http://{}", listener.local_addr().unwrap()));
    let token = CancellationToken::default();
    let client_token = token.clone();
    let (events, received) = mpsc::channel();
    let (finished, result) = mpsc::channel();
    let client = thread::spawn(move || {
        let request = ModelRequest {
            messages: vec![Message::User {
                text: "test".into(),
            }],
            tools: ["spawn_agent", "send_message"]
                .map(|name| ToolSpec {
                    name: name.into(),
                    description: String::new(),
                    parameters: json!({"type":"object"}),
                    risk: ToolRisk::ReadOnly,
                    ..Default::default()
                })
                .into(),
        };
        let response = adapter.complete_stream_with_cancel(
            &request,
            &mut |event| {
                events.send(event).unwrap();
                Ok(())
            },
            &client_token,
        );
        let _ = finished.send(response);
    });

    let (connected, connection) = mpsc::channel();
    thread::spawn(move || {
        let _ = connected.send(listener.accept());
    });
    let (mut socket, _) = connection.recv_timeout(LIMIT).unwrap().unwrap();
    socket.set_read_timeout(Some(LIMIT)).unwrap();
    socket.set_write_timeout(Some(LIMIT)).unwrap();
    let mut reader = BufReader::new(&socket);
    let mut length = None;
    for line in reader.by_ref().lines() {
        let line = line.unwrap();
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = Some(value.trim().parse::<usize>().unwrap());
        }
    }
    let mut bytes = vec![0; length.unwrap()];
    reader.read_exact(&mut bytes).unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["stream"], true);
    assert_eq!(body["tools"][0]["function"]["name"], "spawn_agent");
    assert_eq!(body["tools"][1]["function"]["name"], "send_message");

    write!(
        socket,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{sse}"
    )
    .unwrap();
    after_write(&token, &received, &result);
    let outcome = result
        .recv_timeout(Duration::from_secs(1))
        .expect("adapter waited for EOF");
    drop(socket);
    client.join().unwrap();
    (outcome, received.try_iter().collect())
}

fn assert_stalled_stream_cancels<A: ModelAdapter + 'static>(make: fn(String) -> A) {
    let first = delta(json!([{"index":0,"function":{"name":"spawn_agent","arguments":"{"}}]));
    // Keep the next line unfinished until the adapter has returned.
    let (outcome, remaining) = local_stream(
        make,
        &format!("{first}data: "),
        |token, received, result| {
            assert!(matches!(
                received.recv_timeout(LIMIT).unwrap(),
                ModelStreamEvent::ToolCallDelta(_)
            ));
            assert!(matches!(
                result.recv_timeout(Duration::from_millis(50)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ));
            token.cancel();
        },
    );
    assert!(matches!(outcome, Err(AgentError::Cancelled)), "{outcome:?}");
    assert!(remaining.is_empty());
}

#[test]
fn deepseek_cancels_stalled_stream() {
    assert_stalled_stream_cancels(deepseek);
}

#[test]
fn openai_compatible_cancels_stalled_stream() {
    assert_stalled_stream_cancels(openai);
}

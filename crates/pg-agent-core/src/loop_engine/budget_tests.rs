use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;

use super::*;
use crate::{
    AgentResult, ApprovalResolver, PermissionMode, Session, SessionId, ToolDispatcher, ToolRisk,
    ToolSpec,
};

struct EchoDispatcher;

impl ToolDispatcher for EchoDispatcher {
    fn specs(&self) -> Vec<ToolSpec> {
        vec![ToolSpec {
            name: "echo".into(),
            description: "Echo".into(),
            parameters: json!({"type": "object"}),
            risk: ToolRisk::ReadOnly,
            ..Default::default()
        }]
    }

    fn risk(&self, name: &str) -> Option<ToolRisk> {
        (name == "echo").then_some(ToolRisk::ReadOnly)
    }

    fn execute(&self, _name: &str, arguments: &Value) -> AgentResult<String> {
        Ok(arguments
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string())
    }
}

fn response_with_tokens(mut response: ModelResponse, tokens: usize) -> ModelResponse {
    response.usage = Some(TokenUsage {
        input_tokens: tokens,
        ..Default::default()
    });
    response
}

#[test]
fn default_budget_is_interactive_without_hard_limits() {
    let budget = TurnBudget::default();
    assert_eq!(budget, TurnBudget::interactive());
    assert_eq!(budget.soft_steps, None);
    assert_eq!(budget.hard_steps, None);
    assert_eq!(budget.max_wall_time, None);
    assert_eq!(budget.max_total_tokens, None);
    assert!(budget.warn_wall_time.is_some());
    assert!(budget.warn_total_tokens.is_some());

    let engine = AgentLoop::new(Box::new(MockModelAdapter::new()), EchoDispatcher);
    assert_eq!(engine.turn_budget(), budget);
}

#[test]
fn background_budget_has_bounded_steps_time_and_tokens() {
    let budget = TurnBudget::background();
    assert!(budget.soft_steps.is_some());
    assert!(budget.hard_steps.is_some());
    assert!(budget.warn_wall_time.is_some());
    assert!(budget.max_wall_time.is_some());
    assert!(budget.warn_total_tokens.is_some());
    assert!(budget.max_total_tokens.is_some());
    assert!(budget.soft_steps.unwrap() < budget.hard_steps.unwrap());
    assert!(budget.warn_wall_time.unwrap() < budget.max_wall_time.unwrap());
    assert!(budget.warn_total_tokens.unwrap() < budget.max_total_tokens.unwrap());
}

#[test]
fn token_warning_is_injected_once_past_threshold() {
    let model = MockModelAdapter::new();
    model.push_response(response_with_tokens(
        ModelResponse::tool_call("echo", json!({"text": "a"})),
        60,
    ));
    model.push_response(response_with_tokens(
        ModelResponse::tool_call("echo", json!({"text": "b"})),
        60,
    ));
    model.push_response(ModelResponse::text("done"));
    let budget = TurnBudget {
        warn_total_tokens: Some(100),
        ..TurnBudget::unlimited()
    };
    let engine = AgentLoop::new(Box::new(model), EchoDispatcher).with_turn_budget(budget);
    let mut session = Session::new(SessionId::new("token-warning"));
    assert_eq!(
        engine.run_turn(&mut session, "go").unwrap(),
        TurnEndReason::Completed
    );
    let warnings: Vec<_> = session
        .events()
        .filter_map(|event| match event {
            SessionEvent::System { text } if text.contains("累计模型 token") => {
                Some(text.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("100"));
}

#[test]
fn hard_token_budget_stops_with_budget_exhausted() {
    let model = MockModelAdapter::new();
    model.push_response(response_with_tokens(
        ModelResponse::tool_call("echo", json!({"text": "run"})),
        120,
    ));
    model.push_response(ModelResponse::text("unused"));
    let budget = TurnBudget {
        max_total_tokens: Some(100),
        ..TurnBudget::unlimited()
    };
    let engine = AgentLoop::new(Box::new(model), EchoDispatcher).with_turn_budget(budget);
    let mut session = Session::new(SessionId::new("token-cap"));
    assert_eq!(
        engine.run_turn(&mut session, "go").unwrap(),
        TurnEndReason::BudgetExhausted
    );
    assert!(session.events().any(|event| matches!(
        event,
        SessionEvent::System { text } if text.contains("累计 token 达到上限")
    )));
    assert!(session.events().any(|event| matches!(
        event,
        SessionEvent::TurnEnd { reason } if reason == "budget_exhausted"
    )));
}

#[test]
fn hard_wall_time_budget_stops_with_budget_exhausted() {
    struct SlowAdapter;

    impl ModelAdapter for SlowAdapter {
        fn name(&self) -> &str {
            "slow"
        }

        fn complete(&self, _: &ModelRequest) -> AgentResult<ModelResponse> {
            std::thread::sleep(Duration::from_millis(30));
            Ok(ModelResponse::text("late"))
        }
    }

    let budget = TurnBudget {
        max_wall_time: Some(Duration::from_millis(10)),
        ..TurnBudget::unlimited()
    };
    let engine = AgentLoop::new(Box::new(SlowAdapter), EchoDispatcher).with_turn_budget(budget);
    let mut session = Session::new(SessionId::new("wall-cap"));
    assert_eq!(
        engine.run_turn(&mut session, "go").unwrap(),
        TurnEndReason::BudgetExhausted
    );
    assert!(session.events().any(|event| matches!(
        event,
        SessionEvent::System { text } if text.contains("执行时间达到上限")
    )));
}

struct SlowApproval;

impl ApprovalResolver for SlowApproval {
    fn approve(&self, _: &str, _: &Value) -> AgentResult<bool> {
        std::thread::sleep(Duration::from_millis(150));
        Ok(true)
    }
}

struct DestructiveDispatcher;

impl ToolDispatcher for DestructiveDispatcher {
    fn specs(&self) -> Vec<ToolSpec> {
        vec![ToolSpec {
            name: "danger".into(),
            description: "Dangerous".into(),
            parameters: json!({"type": "object"}),
            risk: ToolRisk::Destructive,
            ..Default::default()
        }]
    }

    fn risk(&self, name: &str) -> Option<ToolRisk> {
        (name == "danger").then_some(ToolRisk::Destructive)
    }

    fn execute(&self, _name: &str, _: &Value) -> AgentResult<String> {
        Ok("executed".into())
    }
}

#[test]
fn approval_wait_does_not_consume_wall_time_budget() {
    let model = MockModelAdapter::new();
    model.push_response(ModelResponse::tool_call("danger", json!({})));
    model.push_response(ModelResponse::text("done"));
    let budget = TurnBudget {
        max_wall_time: Some(Duration::from_millis(100)),
        ..TurnBudget::unlimited()
    };
    let engine = AgentLoop::new(Box::new(model), DestructiveDispatcher)
        .with_permission(PermissionMode::Trust)
        .with_approval(Box::new(SlowApproval))
        .with_turn_budget(budget);
    let mut session = Session::new(SessionId::new("approval-pause"));
    assert_eq!(
        engine.run_turn(&mut session, "go").unwrap(),
        TurnEndReason::Completed
    );
}

#[test]
fn soft_step_warning_fires_once_without_stopping() {
    let model = MockModelAdapter::new();
    for index in 0..3 {
        model.push_response(ModelResponse::tool_call(
            "echo",
            json!({"text": format!("step-{index}")}),
        ));
    }
    model.push_response(ModelResponse::text("done"));
    let budget = TurnBudget {
        soft_steps: Some(2),
        ..TurnBudget::unlimited()
    };
    let engine = AgentLoop::new(Box::new(model), EchoDispatcher).with_turn_budget(budget);
    let mut session = Session::new(SessionId::new("soft-steps"));
    assert_eq!(
        engine.run_turn(&mut session, "go").unwrap(),
        TurnEndReason::Completed
    );
    let warnings: Vec<_> = session
        .events()
        .filter_map(|event| match event {
            SessionEvent::System { text } if text.contains("软上限") => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(warnings.len(), 1);
    assert_eq!(
        session
            .events()
            .filter(|event| matches!(event, SessionEvent::ToolCall { .. }))
            .count(),
        3
    );
}

#[test]
fn hard_steps_budget_stops_with_max_steps() {
    let model = MockModelAdapter::new();
    for index in 0..3 {
        model.push_response(ModelResponse::tool_call(
            "echo",
            json!({"text": format!("step-{index}")}),
        ));
    }
    let budget = TurnBudget {
        hard_steps: Some(2),
        ..TurnBudget::unlimited()
    };
    let engine = AgentLoop::new(Box::new(model), EchoDispatcher).with_turn_budget(budget);
    let mut session = Session::new(SessionId::new("hard-steps"));
    assert_eq!(
        engine.run_turn(&mut session, "go").unwrap(),
        TurnEndReason::MaxSteps
    );
    assert_eq!(
        session
            .events()
            .filter(|event| matches!(event, SessionEvent::ToolCall { .. }))
            .count(),
        2
    );
}

struct SummaryUsageAdapter {
    main_calls: Arc<Mutex<usize>>,
}

impl ModelAdapter for SummaryUsageAdapter {
    fn name(&self) -> &str {
        "summary-usage"
    }

    fn complete(&self, request: &ModelRequest) -> AgentResult<ModelResponse> {
        if request.tools.is_empty() {
            return Ok(response_with_tokens(
                ModelResponse::text("## Goal\n- summary"),
                500,
            ));
        }
        *self.main_calls.lock().unwrap() += 1;
        Ok(ModelResponse::text("final"))
    }
}

#[test]
fn compaction_summary_tokens_count_toward_turn_budget() {
    let main_calls = Arc::new(Mutex::new(0));
    let adapter = SummaryUsageAdapter {
        main_calls: main_calls.clone(),
    };
    let engine = AgentLoop::new(Box::new(adapter), EchoDispatcher)
        .with_context_spec(crate::ContextSpec {
            auto: true,
            context_window: 1_000,
            max_output_tokens: Some(100),
            effective_window: 1_000,
            reserve_tokens: 100,
            threshold_tokens: 80,
            retain_tokens: 20,
        })
        .with_turn_budget(TurnBudget {
            max_total_tokens: Some(100),
            ..TurnBudget::unlimited()
        });
    let mut session = Session::new(SessionId::new("summary-budget"));
    for index in 0..12 {
        session.append(SessionEvent::User {
            text: format!("history-{index} {}", "x".repeat(300)),
        });
        session.append(SessionEvent::Assistant {
            text: format!("answer-{index} {}", "y".repeat(300)),
        });
    }
    assert_eq!(
        engine.run_turn(&mut session, "go").unwrap(),
        TurnEndReason::BudgetExhausted
    );
    assert_eq!(*main_calls.lock().unwrap(), 0);
    assert!(session.events().any(|event| matches!(
        event,
        SessionEvent::System { text } if text.contains("累计 token 达到上限")
    )));
}

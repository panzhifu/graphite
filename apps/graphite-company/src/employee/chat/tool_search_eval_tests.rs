//! Optional real-model evaluation for `tool_search` behavior.
//!
//! Run explicitly with the local OpenAI-compatible endpoint:
//! `GRAPHITE_EVAL_MODELS=qwenwork/deepseek-flash cargo test --locked -p graphite-company \
//!  tool_search_eval -- --ignored --nocapture`

use std::collections::BTreeSet;
use std::time::Instant;

use pg_agent_core::{
    AgentLoop, AgentResult, ApprovalResolver, ModelProviderConfig, PermissionMode, Session,
    SessionEvent, SessionId, ToolDispatcher, ToolInvocation, ToolPreflight, ToolRisk, ToolSpec,
};
use pg_config::ConfigStore;
use serde_json::{Value, json};

use super::approval::ChatTarget;
use super::prompt;
use crate::company_workbench::company_tools::{CompanyRuntime, ensure_default_boss};
use crate::company_workbench::tool_search::{TOOL_SEARCH_NAME, ToolSearchArgs};

struct AllowAll;

impl ApprovalResolver for AllowAll {
    fn approve(&self, _: &str, _: &Value) -> AgentResult<bool> {
        Ok(true)
    }

    fn approve_explicit(&self, _: &str, _: &Value) -> AgentResult<bool> {
        Ok(true)
    }
}

/// Delegates `tool_search` to the real dispatcher; mocks other tool execution
/// so evaluation never mutates the temporary company.
struct EvalDispatcher {
    inner: crate::company_workbench::company_tools::CompanyDispatcher,
}

impl ToolDispatcher for EvalDispatcher {
    fn specs(&self) -> Vec<ToolSpec> {
        self.inner.specs()
    }

    fn risk(&self, name: &str) -> Option<ToolRisk> {
        self.inner.risk(name)
    }

    fn allows(&self, name: &str, arguments: &Value) -> bool {
        self.inner.allows(name, arguments)
    }

    fn execute(&self, name: &str, arguments: &Value) -> AgentResult<String> {
        if name == TOOL_SEARCH_NAME {
            self.inner.execute(name, arguments)
        } else {
            Ok(mock_result(name))
        }
    }

    fn execute_with(&self, call: &ToolInvocation<'_>) -> AgentResult<String> {
        if call.name == TOOL_SEARCH_NAME {
            self.inner.execute_with(call)
        } else {
            Ok(mock_result(call.name))
        }
    }

    fn preflight(&self, call: &ToolInvocation<'_>) -> ToolPreflight {
        if call.name == TOOL_SEARCH_NAME {
            self.inner.preflight(call)
        } else {
            ToolPreflight::Allow
        }
    }

    fn postflight(
        &self,
        call: &ToolInvocation<'_>,
        output: AgentResult<String>,
    ) -> AgentResult<String> {
        if call.name == TOOL_SEARCH_NAME {
            self.inner.postflight(call, output)
        } else {
            output
        }
    }

    fn unavailable_reason(&self, name: &str) -> Option<String> {
        self.inner.unavailable_reason(name)
    }

    fn drain_loaded_tools(&self) -> Vec<String> {
        self.inner.drain_loaded_tools()
    }
}

fn mock_result(name: &str) -> String {
    json!({
        "ok": true,
        "mock": true,
        "tool": name,
        "note": "evaluation harness: execution mocked"
    })
    .to_string()
}

struct ModelConfig {
    provider: String,
    api: String,
    base_url: String,
    model: String,
}

fn model_configs() -> Vec<ModelConfig> {
    let config = pg_config::FileConfigStore::with_default_directory()
        .load()
        .unwrap_or_else(|_| pg_config::AppConfig::default());
    let models = std::env::var("GRAPHITE_EVAL_MODELS")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| config.ai.model.clone());
    let base_url =
        std::env::var("GRAPHITE_EVAL_BASE_URL").unwrap_or_else(|_| config.ai.base_url.clone());
    models
        .split(',')
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .map(|model| ModelConfig {
            provider: config.ai.provider.clone(),
            api: config.ai.api.clone(),
            base_url: base_url.clone(),
            model: model.to_owned(),
        })
        .collect()
}

#[test]
#[ignore = "requires a running OpenAI-compatible model endpoint; run with --ignored --nocapture"]
fn tool_search_eval_models() {
    let cases: &[(&str, Option<&str>)] = &[
        (
            "帮我把 Tide 项目的优先级调高",
            Some("company.project.update"),
        ),
        (
            "给所有在职员工广播一条通知",
            Some("company.message.broadcast"),
        ),
        (
            "搜索一下员工记忆里关于石墨的记录",
            Some("company.memory.query"),
        ),
        (
            "任务「整理工具搜索评测报告」还没分配负责人，帮我推荐一个最合适的人选",
            Some("company.task.match"),
        ),
        ("列出当前有哪些终端会话", Some("developer.terminal.list")),
        ("预览一下我的员工形象", Some("company.avatar.preview")),
        (
            "查看已配置的技能市场来源",
            Some("company.skill.source.query"),
        ),
        ("辞退一名员工", Some("company.member.dismiss")),
        ("你好", None),
        ("解释一下 Rust 的所有权规则", None),
    ];
    let configs = model_configs();
    let filter = std::env::var("GRAPHITE_EVAL_FILTER").ok();
    let trace = std::env::var("GRAPHITE_EVAL_TRACE").is_ok();
    for config in configs {
        let started = Instant::now();
        let mut deferred_total = 0usize;
        let mut deferred_search = 0usize;
        let mut top1 = 0usize;
        let mut top8 = 0usize;
        let mut no_search_total = 0usize;
        let mut no_search_ok = 0usize;
        let mut invalid_args = 0usize;
        let mut total_steps = 0usize;
        let mut total_input = 0usize;
        let mut total_output = 0usize;
        let mut errors = Vec::new();
        // Re-run each case while collecting top-8 from the actual result as well.
        for (query, expected) in cases {
            if filter
                .as_deref()
                .is_some_and(|needle| !query.contains(needle))
            {
                continue;
            }
            let dir = tempfile::tempdir().unwrap();
            ensure_default_boss(dir.path()).unwrap();
            let runtime = CompanyRuntime::open_at(dir.path(), "GH-0000").unwrap();
            let resolved = runtime.registry.resolve(runtime.profile, &runtime.access);
            let deferred_tools: Vec<pg_agent_core::ToolSpec> = resolved
                .specs()
                .iter()
                .filter(|spec| spec.exposure() == pg_tool_api::ToolExposure::Deferred)
                .cloned()
                .collect();
            let mut visible_tools: BTreeSet<String> = resolved
                .specs()
                .iter()
                .map(|spec| spec.name.clone())
                .collect();
            if runtime
                .registry
                .discover(runtime.profile, &runtime.access)
                .iter()
                .any(|spec| spec.name == TOOL_SEARCH_NAME)
            {
                visible_tools.insert(TOOL_SEARCH_NAME.into());
            }
            let system_prompt = prompt::system_prompt(
                &ChatTarget {
                    id: "GH-0000".into(),
                    name: "GH-0000".into(),
                    title: "总控".into(),
                    department: "总部".into(),
                    skills: Vec::new(),
                },
                &visible_tools,
                &deferred_tools,
                false,
                false,
            );
            let adapter = ModelProviderConfig {
                provider: config.provider.clone(),
                api: config.api.clone(),
                api_key: None,
                base_url: config.base_url.clone(),
                model: config.model.clone(),
            }
            .into_adapter();
            let Ok(adapter) = adapter else {
                errors.push("adapter creation failed".into());
                continue;
            };
            let dispatcher = EvalDispatcher {
                inner: runtime.into_dispatcher(),
            };
            let agent = AgentLoop::new(adapter, dispatcher)
                .with_system_prompt(system_prompt)
                .with_permission(PermissionMode::Trust)
                .with_context_window(128_000)
                .with_step_limit(Some(5))
                .with_approval(Box::new(AllowAll));
            let mut session = Session::new(SessionId::generate());
            let case_error = agent
                .run_turn(&mut session, *query)
                .err()
                .map(|error| error.to_string());
            if let Some(error) = &case_error {
                errors.push(format!("{query}: {error}"));
            }
            if trace {
                for event in session.events() {
                    eprintln!("    event: {event:?}");
                }
            }
            let mut search_called = false;
            let mut search_queries: Vec<String> = Vec::new();
            let mut loaded_sets: Vec<Vec<String>> = Vec::new();
            let mut case_invalid = false;
            let mut case_steps = 0usize;
            let mut case_input = 0usize;
            let mut case_output = 0usize;
            for event in session.events() {
                match event {
                    SessionEvent::ToolCall {
                        name, arguments, ..
                    } => {
                        if name == TOOL_SEARCH_NAME {
                            search_called = true;
                            if ToolSearchArgs::parse(arguments).is_err() {
                                case_invalid = true;
                            }
                            if let Some(query) = arguments.get("query").and_then(Value::as_str) {
                                search_queries.push(query.to_owned());
                            }
                        }
                    }
                    SessionEvent::ToolResult {
                        name, output, ok, ..
                    } if name == TOOL_SEARCH_NAME => {
                        if !ok {
                            case_invalid = true;
                        }
                        if let Ok(value) = serde_json::from_str::<Value>(output) {
                            if let Some(loaded) = value["loaded"].as_array() {
                                loaded_sets.push(
                                    loaded
                                        .iter()
                                        .filter_map(Value::as_str)
                                        .map(str::to_owned)
                                        .collect(),
                                );
                            }
                        } else {
                            case_invalid = true;
                        }
                    }
                    SessionEvent::Usage {
                        input_tokens: input,
                        output_tokens: output,
                        ..
                    } => {
                        case_steps += 1;
                        case_input += *input;
                        case_output += *output;
                    }
                    _ => {}
                }
            }
            let first_loaded = loaded_sets
                .first()
                .and_then(|loaded| loaded.first())
                .cloned();
            let mut case_top1 = false;
            let mut case_top8 = false;
            if let Some(expected) = expected {
                deferred_total += 1;
                if search_called {
                    deferred_search += 1;
                }
                case_top1 = search_called && first_loaded.as_deref() == Some(*expected);
                case_top8 = loaded_sets
                    .iter()
                    .any(|loaded| loaded.iter().any(|name| name == expected));
                if case_top1 {
                    top1 += 1;
                }
                if case_top8 {
                    top8 += 1;
                }
            } else {
                no_search_total += 1;
                if !search_called {
                    no_search_ok += 1;
                }
            }
            if case_invalid {
                invalid_args += 1;
            }
            total_steps += case_steps;
            total_input += case_input;
            total_output += case_output;
            eprintln!(
                "  case query={query:?} expected={expected:?} search={search_called} search_queries={search_queries:?} first_loaded={first_loaded:?} top1={case_top1} top8={case_top8} invalid={case_invalid} steps={case_steps} tok_in={case_input} tok_out={case_output} error={case_error:?}",
            );
        }
        eprintln!(
            "model={} deferred_cases={} search_trigger={}/{} top1={}/{} top8={}/{} no_search_ok={}/{} invalid_args={} avg_steps={:.2} avg_input_tokens={:.0} avg_output_tokens={:.0} elapsed={:.1}s errors={:?}",
            config.model,
            deferred_total,
            deferred_search,
            deferred_total,
            top1,
            deferred_total,
            top8,
            deferred_total,
            no_search_ok,
            no_search_total,
            invalid_args,
            total_steps as f64 / cases.len().max(1) as f64,
            total_input as f64 / cases.len().max(1) as f64,
            total_output as f64 / cases.len().max(1) as f64,
            started.elapsed().as_secs_f64(),
            errors,
        );
    }
}

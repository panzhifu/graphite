use pg_tool_api::{Principal, ToolRisk, ToolRuntime, ToolSpec};
use serde_json::json;

fn main() -> Result<(), pg_tool_api::AccessDenied> {
    let mut tools = ToolRuntime::new().with_authorizer(|caller: &Principal, spec, _| {
        matches!(caller, Principal::User(id) if id == "owner") && spec.name == "notes.count"
    });
    let spec = ToolSpec {
        name: "notes.count".into(),
        description: "Count notes".into(),
        parameters: json!({"type":"object"}),
        risk: ToolRisk::ReadOnly,
    };
    assert!(tools.register(spec, |notes: &[&str]| notes.len()));
    let user = Principal::User("owner".into());
    let notes = ["one", "two"];
    let count = tools.invoke(
        &user,
        &tools.discover(&user)[0].name,
        &json!({}),
        |count, _| count(&notes),
    )?;
    println!("notes = {count}");
    Ok(())
}

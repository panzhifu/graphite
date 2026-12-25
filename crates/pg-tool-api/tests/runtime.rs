#![cfg(feature = "runtime")]
use pg_tool_api::{AccessDenied, Principal, ToolRisk, ToolRuntime, ToolSpec};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

fn spec(risk: ToolRisk) -> ToolSpec {
    ToolSpec {
        name: "update".into(),
        description: "update".into(),
        risk,
        parameters: json!({}),
    }
}

#[test]
fn registration_neither_grants_access_nor_replaces_a_binding() {
    let mut tools = ToolRuntime::new();
    assert!(tools.register(spec(ToolRisk::Write), 5));
    assert!(!tools.register(spec(ToolRisk::ReadOnly), 9));
    let user = Principal::User("owner".into());
    assert!(tools.discover(&user).is_empty());
    assert_eq!(
        tools.invoke(&user, "update", &json!({}), |_, _| panic!()),
        Err::<(), _>(AccessDenied)
    );
    let tools = tools.with_authorizer(|_, _, _| true);
    assert_eq!(tools.discover(&user), [spec(ToolRisk::Write)]);
    assert_eq!(tools.invoke(&user, "update", &json!({}), |n, _| *n), Ok(5));
}

#[test]
fn scope_and_liveness_are_checked_at_use_with_borrowed_context() {
    trait Action {
        fn apply(&self, context: &mut usize);
    }
    struct Increment;
    impl Action for Increment {
        fn apply(&self, context: &mut usize) {
            *context += 1;
        }
    }
    let allowed = Arc::new(AtomicBool::new(true));
    let flag = allowed.clone();
    let mut tools = ToolRuntime::<Box<dyn Action>>::new().with_authorizer(move |who, _, args| {
        *who == Principal::Agent("a".into())
            && flag.load(Ordering::SeqCst)
            && args.is_none_or(|a| a["target"] == 1)
    });
    assert!(tools.register(spec(ToolRisk::Write), Box::new(Increment)));
    let args = json!({"target":1,"caller":"a"});
    let agent = Principal::Agent("a".into());
    let mut count = 0;
    for who in [
        Principal::Agent("b".into()),
        Principal::Plugin("a".into()),
        Principal::Workflow("a".into()),
        Principal::User("a".into()),
    ] {
        assert!(tools.discover(&who).is_empty());
        for name in ["update", "missing"] {
            assert_eq!(
                tools.invoke(&who, name, &args, |b, _| b.apply(&mut count)),
                Err(AccessDenied)
            );
        }
    }
    assert!(
        tools
            .invoke(&agent, "update", &json!({"target":2}), |b, _| b
                .apply(&mut count))
            .is_err()
    );
    tools
        .invoke(&agent, "update", &args, |b, _| b.apply(&mut count))
        .unwrap();
    assert_eq!(tools.discover(&agent).len(), 1);
    allowed.store(false, Ordering::SeqCst);
    assert!(
        tools
            .invoke(&agent, "update", &args, |b, _| b.apply(&mut count))
            .is_err()
    );
    assert_eq!(count, 1);
}

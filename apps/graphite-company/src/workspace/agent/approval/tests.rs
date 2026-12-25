use super::*;
use serde_json::json;
use std::thread;

fn receive(events: &async_channel::Receiver<Event>) -> Request {
    let Event::Ask(request) = events.recv_blocking().unwrap() else {
        panic!("expected an approval");
    };
    request
}

fn member(events: &Sender<Event>, name: &str) -> Approval {
    Approval {
        origin: Origin::Member(name.into()),
        events: events.clone(),
        cancel: CancellationToken::default(),
    }
}

#[test]
fn interleaved_calls_keep_their_own_payload_and_decision() {
    let (tx, rx) = async_channel::bounded(8);
    let mut activity = Activity::default();
    activity.begin();
    let first = member(&tx, "甲");
    let second = member(&tx, "乙");
    thread::scope(|scope| {
        let a = scope.spawn(|| first.approve("canvas.create_node", &json!({"text":"乙"})));
        let request = receive(&rx);
        let id = request.id;
        activity.enqueue(request);
        let b = scope.spawn(|| second.approve("canvas.undo", &json!({})));
        let request = receive(&rx);
        let other_id = request.id;
        activity.enqueue(request);
        let front = activity.front().unwrap();
        assert_eq!(activity.len(), 2);
        assert_eq!(front.origin, Origin::Member("甲".into()));
        assert_eq!(front.tool, "canvas.create_node");
        assert_eq!(front.arguments, json!({"text":"乙"}));
        assert_eq!(activity.resolve(other_id, true), None);
        assert_eq!(activity.resolve(id, false), Some(false));
        assert!(!a.join().unwrap().unwrap());
        assert_eq!(activity.resolve(id, true), None);
        assert_eq!(activity.front().unwrap().origin, second.origin);
        assert_eq!(activity.resolve(other_id, true), Some(true));
        assert!(b.join().unwrap().unwrap());
        assert!(activity.front().is_none());
        assert!(activity.is_active());
    });
}

#[test]
fn interrupted_member_wakes_without_a_click_and_does_not_approve_the_next_call() {
    let (tx, rx) = async_channel::bounded(8);
    let mut activity = Activity::default();
    let turn = activity.begin();
    let first = member(&tx, "甲");
    let second = member(&tx, "乙");
    thread::scope(|scope| {
        let a = scope.spawn(|| first.approve("a", &Value::Null));
        let request = receive(&rx);
        let stale = request.id;
        activity.enqueue(request);
        let b = scope.spawn(|| second.approve("b", &Value::Null));
        activity.enqueue(receive(&rx));
        first.cancel.cancel();
        assert!(matches!(a.join().unwrap(), Err(AgentError::Cancelled)));
        assert!(matches!(rx.try_recv(), Ok(Event::PruneApprovals)));
        assert_eq!(activity.resolve(stale, true), None);
        assert_eq!(activity.len(), 1);
        assert!(activity.accepts(&turn));
        let id = activity.front().unwrap().id;
        assert_eq!(activity.resolve(id, false), Some(false));
        assert!(!b.join().unwrap().unwrap());
    });
}

#[test]
fn stopping_drops_all_waiters_and_old_tokens_cannot_target_new_activities() {
    let (tx, rx) = async_channel::bounded(8);
    let mut activity = Activity::default();
    let old = activity.begin();
    let first = member(&tx, "甲");
    let second = member(&tx, "乙");
    thread::scope(|scope| {
        let a = scope.spawn(|| first.approve("a", &Value::Null));
        activity.enqueue(receive(&rx));
        let b = scope.spawn(|| second.approve("b", &Value::Null));
        activity.enqueue(receive(&rx));
        activity.stop();
        assert!(!a.join().unwrap().unwrap());
        assert!(!b.join().unwrap().unwrap());
    });
    assert!(!activity.is_active());
    assert_eq!(activity.len(), 0);
    assert!(old.is_cancelled());
    let current = activity.begin();
    assert!(!activity.accepts(&old));
    assert!(activity.accepts(&current));
    drop(activity);
    assert!(current.is_cancelled());
}

#[test]
fn late_and_disconnected_requests_leave_no_approval_behind() {
    let (tx, rx) = async_channel::bounded(8);
    let mut activity = Activity::default();
    activity.begin();
    let first = member(&tx, "甲");
    let second = member(&tx, "乙");
    thread::scope(|scope| {
        let a = scope.spawn(|| first.approve("a", &Value::Null));
        let late = receive(&rx);
        first.cancel.cancel();
        activity.enqueue(late);
        assert!(matches!(a.join().unwrap(), Err(AgentError::Cancelled)));
        assert!(activity.front().is_none());
        let _ = rx.try_recv();
        let b = scope.spawn(|| second.approve("b", &Value::Null));
        let request = receive(&rx);
        let id = request.id;
        activity.enqueue(request);
        rx.close();
        assert!(b.join().unwrap().is_err());
        assert_eq!(activity.resolve(id, true), None);
        assert!(activity.front().is_none());
        assert!(second.approve("closed", &Value::Null).is_err());
    });
}

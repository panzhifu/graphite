use super::*;
use crate::{TaskNodeStatus, parse_markdown};

#[test]
fn text_cards_share_controls_without_losing_distinct_body_data() {
    let mut task = TaskNode::new("任务");
    task.assignee = Some("GH-9001".parse().unwrap());
    task.status = TaskNodeStatus::InProgress;
    task.description = "只改标题".into();
    let mut doc = DocumentNode::new("文档");
    doc.body = parse_markdown("# 标题\n\n正文").unwrap();
    for original in [CompanyContent::Task(task), CompanyContent::Document(doc)] {
        assert_eq!(original.kind(), TEXT_CARD);
        let bytes = original.encode().unwrap();
        let mut copy = CompanyContent::decode(TEXT_CARD, CONTENT_VERSION, &bytes).unwrap();
        assert!(!copy.set_title(original.title().into()).unwrap());
        assert!(copy.set_title("副本".into()).unwrap());
        assert_ne!(original, copy);
        assert_eq!(original.encode().unwrap(), bytes);
        copy.set_title(original.title().into()).unwrap();
        assert_eq!(copy, original);
    }
}

#[test]
fn references_contain_only_the_shared_employee_id() {
    let original = CompanyContent::Reference("GH-9001".parse().unwrap());
    let raw = original.encode().unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&raw).unwrap(),
        serde_json::json!({"type":"reference","value":"GH-9001"})
    );
    let mut copied = CompanyContent::decode(DISPLAY_CARD, CONTENT_VERSION, &raw).unwrap();
    assert_eq!(copied.employee_id(), original.employee_id());
    assert_eq!(
        copied.set_title("另一个人".into()),
        Err(ContentError::ReadOnly)
    );
    assert_eq!(copied.encode().unwrap(), raw);
}

#[test]
fn reject_unrecognized_or_mismatched_content_before_any_edit() {
    let bytes = CompanyContent::Task(TaskNode::new("任务"))
        .encode()
        .unwrap();
    assert_eq!(
        CompanyContent::decode(DISPLAY_CARD, CONTENT_VERSION, &bytes),
        Err(ContentError::MismatchedBehavior)
    );
    assert_eq!(
        CompanyContent::decode(KindId::new(), CONTENT_VERSION, &bytes),
        Err(ContentError::MismatchedBehavior)
    );
    assert_eq!(
        CompanyContent::decode(TEXT_CARD, 99, &bytes),
        Err(ContentError::UnsupportedVersion(99))
    );
    let mut task = TaskNode::new("任务");
    task.schema_version = 99;
    let unsupported = CompanyContent::Task(task);
    assert_eq!(
        unsupported.encode(),
        Err(ContentError::UnsupportedVersion(99))
    );
    assert_eq!(
        CompanyContent::decode(
            TEXT_CARD,
            CONTENT_VERSION,
            &serde_json::to_vec(&unsupported).unwrap()
        ),
        Err(ContentError::UnsupportedVersion(99))
    );
    for (kind,data) in [
        (TEXT_CARD,&[0xff,0x00,0xfe][..]),
        (DISPLAY_CARD,br#"{"type":"reference","value":"wrong"}"#),
        (DISPLAY_CARD,br#"{"type":"reference","value":"GH-0001","profile":{}}"#),
        (TEXT_CARD,br#"{"type":"future","value":{}}"#),
        (TEXT_CARD,br#"{"type":"document","value":{"schema_version":1,"title":"d","body":{"blocks":[{"kind":"paragraph","text":"x","extra":1}]}}}"#),
    ] {
        assert_eq!(CompanyContent::decode(kind,CONTENT_VERSION,data),Err(ContentError::UnsupportedData));
    }
}

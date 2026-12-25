use graphite_company_model::{CompanyContent, TaskNode};
use pg_model::Node;

use super::{Panel, Row};

/// Decoded summary of a task node for painting.
pub(crate) struct Summary {
    pub title: String,
    pub status_label: String,
    /// `None` when the task is unassigned.
    pub assignee: Option<String>,
    pub description: String,
}

fn payload_of(node: &Node) -> Option<TaskNode> {
    match CompanyContent::read(node).ok()? {
        CompanyContent::Task(value) => Some(value),
        _ => None,
    }
}

/// Read the task payload into a display [`Summary`].
pub(crate) fn summary_of(node: &Node) -> Option<Summary> {
    let task = payload_of(node)?;
    Some(Summary {
        title: task.title,
        status_label: task.status.label().to_owned(),
        assignee: task.assignee.map(|id| id.as_str().to_owned()),
        description: task.description,
    })
}

/// Panel for a task node. Rows only reserve the default size; the card is
/// painted by the dedicated branch in `paint/company.rs`.
pub(crate) fn task_panel() -> &'static Panel {
    const ROWS: &[Row] = &[
        Row::Text {
            key: "task.title",
            placeholder: "任务标题",
            lines: 1,
        },
        Row::Text {
            key: "task.description",
            placeholder: "任务描述",
            lines: 3,
        },
    ];
    const PANEL: Panel = Panel {
        title: "任务",
        width: 220.,
        rows: ROWS,
    };
    &PANEL
}

#[cfg(test)]
mod tests {
    use pg_model::{ActorId, Node, Revision, Transform2D};

    use super::*;

    fn test_node(json: Option<&str>) -> Node {
        let mut node = Node::new(
            graphite_company_model::TEXT_CARD,
            Transform2D::default(),
            Revision::new(0, ActorId::from_u128(1)),
        );
        if let Some(json) = json
            && let Ok(value) = serde_json::from_str(json)
        {
            node.content = CompanyContent::Task(value).content().unwrap();
        }
        node
    }

    fn task_json(title: &str, status: &str, assignee: Option<&str>) -> String {
        match assignee {
            Some(a) => format!(
                r#"{{"schema_version":1,"title":"{title}","status":"{status}","assignee":"{a}"}}"#
            ),
            None => format!(r#"{{"schema_version":1,"title":"{title}","status":"{status}"}}"#),
        }
    }

    #[test]
    fn summary_reads_fields() {
        let node = test_node(Some(&task_json("生成形象", "in_progress", Some("GH-0004"))));
        let s = summary_of(&node).expect("summary");
        assert_eq!(s.title, "生成形象");
        assert_eq!(s.status_label, "进行中");
        assert_eq!(s.assignee.as_deref(), Some("GH-0004"));
    }

    #[test]
    fn summary_is_none_without_payload() {
        assert!(summary_of(&test_node(None)).is_none());
    }

    #[test]
    fn unassigned_task_has_no_assignee() {
        let node = test_node(Some(&task_json("待定", "proposed", None)));
        assert!(summary_of(&node).unwrap().assignee.is_none());
    }
}

//! Task board lane ordering, visibility and persisted view preferences.

use pg_config::{ConfigStore as _, FileConfigStore};

use super::TaskView;
use super::actions::TaskFilter;

const TASK_VIEW_BOARD: &str = "board";
const TASK_VIEW_LIST: &str = "list";

pub(super) fn resolve_lane_order(keys: Option<&[String]>) -> Vec<TaskFilter> {
    let mut order = Vec::with_capacity(TaskFilter::LANES.len());
    if let Some(keys) = keys {
        for key in keys {
            if let Some(lane) = TaskFilter::from_key(key)
                && lane != TaskFilter::All
                && !order.contains(&lane)
            {
                order.push(lane);
            }
        }
    }
    for lane in TaskFilter::LANES {
        if !order.contains(&lane) {
            order.push(lane);
        }
    }
    order
}

pub(super) fn resolve_hidden_lanes(keys: Option<&[String]>) -> Vec<TaskFilter> {
    let mut hidden = Vec::new();
    if let Some(keys) = keys {
        for key in keys {
            if let Some(lane) = TaskFilter::from_key(key)
                && lane != TaskFilter::All
                && !hidden.contains(&lane)
            {
                hidden.push(lane);
            }
        }
    }
    hidden
}

pub(super) fn view_key(view: TaskView) -> &'static str {
    match view {
        TaskView::Board => TASK_VIEW_BOARD,
        TaskView::List => TASK_VIEW_LIST,
    }
}

pub(super) fn view_from_key(key: &str) -> Option<TaskView> {
    match key {
        TASK_VIEW_BOARD => Some(TaskView::Board),
        TASK_VIEW_LIST => Some(TaskView::List),
        _ => None,
    }
}

pub(super) fn load_embedded_view() -> TaskView {
    let config = FileConfigStore::with_default_directory()
        .load()
        .unwrap_or_default();
    config
        .company_ui
        .task_embedded_view
        .as_deref()
        .and_then(view_from_key)
        .unwrap_or(TaskView::List)
}

pub(super) fn save_embedded_view(view: TaskView) {
    let _ = pg_config::update(&FileConfigStore::with_default_directory(), |config| {
        config.company_ui.task_embedded_view = Some(view_key(view).to_owned());
    });
}

pub(super) fn load_board_preferences() -> (TaskView, Vec<TaskFilter>, Vec<TaskFilter>) {
    let config = FileConfigStore::with_default_directory()
        .load()
        .unwrap_or_default();
    let view = config
        .company_ui
        .task_view
        .as_deref()
        .and_then(view_from_key)
        .unwrap_or(TaskView::Board);
    let lane_order = resolve_lane_order(config.company_ui.task_lane_order.as_deref());
    let hidden_lanes = resolve_hidden_lanes(config.company_ui.task_hidden_lanes.as_deref());
    (view, lane_order, hidden_lanes)
}

pub(super) fn save_board_preferences(
    view: TaskView,
    lane_order: &[TaskFilter],
    hidden_lanes: &[TaskFilter],
) {
    let _ = pg_config::update(&FileConfigStore::with_default_directory(), |config| {
        config.company_ui.task_view = Some(view_key(view).to_owned());
        config.company_ui.task_lane_order = Some(
            lane_order
                .iter()
                .map(|lane| lane.key().to_owned())
                .collect(),
        );
        config.company_ui.task_hidden_lanes = Some(
            hidden_lanes
                .iter()
                .map(|lane| lane.key().to_owned())
                .collect(),
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lane_order_fills_missing_and_drops_unknown_or_duplicates() {
        let keys = vec![
            "unknown".to_owned(),
            "review".to_owned(),
            "review".to_owned(),
            "todo".to_owned(),
        ];
        let order = resolve_lane_order(Some(&keys));
        assert_eq!(order.len(), TaskFilter::LANES.len());
        assert_eq!(order[0], TaskFilter::Review);
        assert_eq!(order[1], TaskFilter::Todo);
        assert_eq!(order[2], TaskFilter::InProgress);
        assert_eq!(resolve_lane_order(None), TaskFilter::LANES.to_vec());
    }

    #[test]
    fn hidden_lanes_ignore_unknown_and_duplicates() {
        let keys = vec![
            "unknown".to_owned(),
            "blocked".to_owned(),
            "blocked".to_owned(),
            "todo".to_owned(),
        ];
        assert_eq!(
            resolve_hidden_lanes(Some(&keys)),
            vec![TaskFilter::Blocked, TaskFilter::Todo]
        );
        assert!(resolve_hidden_lanes(None).is_empty());
    }

    #[test]
    fn view_keys_round_trip() {
        assert_eq!(
            view_from_key(view_key(TaskView::Board)),
            Some(TaskView::Board)
        );
        assert_eq!(
            view_from_key(view_key(TaskView::List)),
            Some(TaskView::List)
        );
        assert_eq!(view_from_key("unknown"), None);
    }
}

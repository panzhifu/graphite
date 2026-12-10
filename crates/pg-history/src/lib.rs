//! Undo/redo history built on GPUI Base's `UndoHistory`.

mod change;

pub use change::GraphChange;
pub use gpui_base::UndoHistory;

pub const DEFAULT_HISTORY_LIMIT: usize = 200;

pub fn create_history<T>() -> UndoHistory<T> {
    UndoHistory::new().max_undos(DEFAULT_HISTORY_LIMIT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_supports_undo_and_redo() {
        let mut history = create_history();

        history.push(1);
        history.push(2);

        assert_eq!(history.undo(), Some(vec![2]));
        assert_eq!(history.redo(), Some(vec![2]));
    }

    #[test]
    fn history_can_group_changes() {
        let mut history = create_history();

        history.start_grouping();
        history.push(1);
        history.push(2);
        history.end_grouping();

        assert_eq!(history.undo(), Some(vec![2, 1]));
        assert_eq!(history.redo(), Some(vec![1, 2]));
    }
}

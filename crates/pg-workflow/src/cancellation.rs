use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// Cooperative cancellation handle for a workflow run.
#[derive(Debug, Default, Clone)]
pub struct WorkflowCancellation(Arc<AtomicBool>);

impl WorkflowCancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

impl PartialEq for WorkflowCancellation {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for WorkflowCancellation {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clones_share_cancellation_state() {
        let first = WorkflowCancellation::default();
        let second = first.clone();
        assert_eq!(first, second);
        assert!(!second.is_cancelled());
        first.cancel();
        assert!(second.is_cancelled());
    }

    #[test]
    fn independent_tokens_do_not_cancel_each_other() {
        let first = WorkflowCancellation::default();
        let second = WorkflowCancellation::default();
        assert_ne!(first, second);
        first.cancel();
        assert!(!second.is_cancelled());
    }
}

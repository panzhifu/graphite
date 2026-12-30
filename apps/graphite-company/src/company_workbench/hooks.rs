//! Company hook integration surface backed by `pg-hooks`.

pub use pg_hooks::{HookDispatcher, HookSource, HookSpec};

/// Build a dispatcher from manifest/config hooks, skipping untrusted project hooks.
pub fn dispatcher_for(specs: Vec<HookSpec>, trusted_project: bool) -> HookDispatcher {
    let filtered = specs
        .into_iter()
        .filter(|spec| trusted_project || spec.source != HookSource::Project)
        .collect();
    HookDispatcher::new(filtered)
}

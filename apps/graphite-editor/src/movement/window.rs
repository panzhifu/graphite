use crate::workspace::agent::AgentTools;
use pg_model::AgentToolDescriptor;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Default)]
pub(crate) struct WindowTools(Arc<Mutex<WindowState>>);

#[derive(Default)]
struct WindowState {
    plugins: Vec<AgentToolDescriptor>,
    permission: String,
    generation: Option<Generation>,
}

struct Generation {
    active: Arc<AtomicBool>,
    tools: Arc<AgentTools>,
}

impl Drop for Generation {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
    }
}

impl WindowTools {
    pub(crate) fn agent(&self) -> Arc<AgentTools> {
        let mut state = self.0.lock().expect("window tools");
        let WindowState {
            plugins,
            generation,
            ..
        } = &mut *state;
        let current = generation.get_or_insert_with(|| {
            let active = Arc::new(AtomicBool::new(true));
            let tools = Arc::new(AgentTools::new(plugins.clone(), active.clone()));
            Generation { active, tools }
        });
        current.tools.clone()
    }

    pub(crate) fn plugins(&self, plugins: Vec<AgentToolDescriptor>) {
        let mut state = self.0.lock().expect("window tools");
        state.generation = None;
        state.plugins = plugins;
    }

    pub(crate) fn set_permission(&self, mode: &str) {
        let mut state = self.0.lock().expect("window tools");
        if state.permission != mode {
            state.generation = None;
            mode.clone_into(&mut state.permission);
        }
    }
}

use std::collections::VecDeque;
use std::sync::Mutex;

use super::{ModelAdapter, ModelRequest, ModelResponse};
use crate::error::{AgentError, AgentResult};

pub struct MockModelAdapter {
    responses: Mutex<VecDeque<ModelResponse>>,
}

impl MockModelAdapter {
    pub fn new() -> Self {
        Self {
            responses: Mutex::new(VecDeque::new()),
        }
    }

    pub fn push_response(&self, response: ModelResponse) {
        self.responses.lock().unwrap().push_back(response);
    }
}

impl Default for MockModelAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl ModelAdapter for MockModelAdapter {
    fn name(&self) -> &str {
        "mock"
    }

    fn complete(&self, _: &ModelRequest) -> AgentResult<ModelResponse> {
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| AgentError::InvalidEvent("no mock response queued".into()))
    }
}

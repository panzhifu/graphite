//! Structured form interaction contracts shared by external agent backends.

use crate::error::AgentResult;

/// Origin of one structured form request shown to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendFormOrigin {
    UserInput,
    Elicitation { server: String, mode: String },
}

/// One field in a structured form request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendFormField {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
    pub options: Vec<String>,
    pub secret: bool,
    pub required: bool,
    pub default_value: Option<String>,
}

/// Structured form shown to the host user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendFormRequest {
    pub origin: BackendFormOrigin,
    pub title: String,
    pub description: String,
    pub fields: Vec<BackendFormField>,
    /// URL to open for `mode == "url"` elicitation.
    pub url: Option<String>,
}

/// Values submitted for a structured form, keyed by field id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BackendFormResponse {
    pub values: std::collections::BTreeMap<String, String>,
}

/// Host UI capable of collecting structured answers from the user.
pub trait BackendInteraction: Send + Sync {
    /// Return `None` when the user cancels the form.
    fn request_form(&self, request: BackendFormRequest)
    -> AgentResult<Option<BackendFormResponse>>;
}

use serde::{Deserialize, Serialize};

/// A base64-encoded image attachment sent to a vision-capable model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelImage {
    pub mime: String,
    pub data: String,
}

impl ModelImage {
    pub fn new(mime: impl Into<String>, data: impl Into<String>) -> Self {
        Self {
            mime: mime.into(),
            data: data.into(),
        }
    }
}

use serde::{Deserialize, Serialize};

use crate::{ActorId, Attributes};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PrincipalKind {
    User,
    Agent,
    Service,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Principal {
    pub id: ActorId,
    pub kind: PrincipalKind,
    pub attributes: Attributes,
}

impl Principal {
    pub fn new(id: ActorId, kind: PrincipalKind) -> Self {
        Self {
            id,
            kind,
            attributes: Attributes::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Read,
    Write,
    Create,
    Delete,
    Traverse,
}

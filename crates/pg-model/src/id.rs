use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::{Error as UuidError, Uuid};

macro_rules! define_id {
    ($name:ident) => {
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(Uuid);

        #[allow(clippy::new_without_default)]
        impl $name {
            pub fn new() -> Self {
                Self(Uuid::now_v7())
            }

            pub const fn from_u128(value: u128) -> Self {
                Self(Uuid::from_u128(value))
            }

            pub fn parse(value: &str) -> Result<Self, UuidError> {
                Ok(Self(Uuid::parse_str(value)?))
            }

            pub const fn get(self) -> Uuid {
                self.0
            }
        }

        impl From<Uuid> for $name {
            fn from(value: Uuid) -> Self {
                Self(value)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }
    };
}

define_id!(ProjectId);
define_id!(DocumentId);
define_id!(CanvasId);
define_id!(NodeId);
define_id!(EdgeId);
define_id!(AssetId);
define_id!(ActorId);
define_id!(KindId);
define_id!(TransactionId);
define_id!(EventId);
define_id!(OperationId);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Revision {
    lamport: u64,
    peer: ActorId,
}

impl Revision {
    pub fn new(lamport: u64, peer: ActorId) -> Self {
        Self { lamport, peer }
    }

    pub fn lamport(self) -> u64 {
        self.lamport
    }

    pub fn peer(self) -> ActorId {
        self.peer
    }

    pub fn tick(self, actor: ActorId) -> Self {
        let next = if self.peer == actor {
            self.lamport
        } else {
            self.lamport + 1
        };
        Self::new(next, actor)
    }
}

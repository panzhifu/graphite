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

        impl $name {
            /// Generate a new time-ordered globally unique ID.
            pub fn new() -> Self {
                Self(Uuid::now_v7())
            }

            pub fn from_uuid(value: Uuid) -> Self {
                Self(value)
            }

            pub fn from_u128(value: u128) -> Self {
                Self(Uuid::from_u128(value))
            }

            pub fn parse(value: &str) -> Result<Self, UuidError> {
                Ok(Self(Uuid::parse_str(value)?))
            }

            pub fn get(self) -> Uuid {
                self.0
            }

            pub fn as_uuid(&self) -> &Uuid {
                &self.0
            }
        }

        impl From<Uuid> for $name {
            fn from(value: Uuid) -> Self {
                Self(value)
            }
        }

        impl std::str::FromStr for $name {
            type Err = UuidError;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Self::parse(value)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }
    };
}

define_id!(CanvasId);
define_id!(NodeId);
define_id!(EdgeId);
define_id!(AssetId);
define_id!(CameraId);
define_id!(ActorId);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct OperationId {
    actor: ActorId,
    sequence: u64,
}

impl OperationId {
    pub fn new(actor: ActorId, sequence: u64) -> Self {
        Self { actor, sequence }
    }

    pub fn actor(self) -> ActorId {
        self.actor
    }

    pub fn sequence(self) -> u64 {
        self.sequence
    }
}

impl fmt::Display for OperationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.actor, self.sequence)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_ids_are_uuid_v7_and_distinct() {
        let first = NodeId::new();
        let second = NodeId::new();

        assert_ne!(first, second);
        assert_eq!(first.get().get_version_num(), 7);
    }

    #[test]
    fn ids_round_trip_through_string_and_uuid() {
        let uuid = Uuid::now_v7();
        let id = NodeId::from_uuid(uuid);

        assert_eq!(id.get(), uuid);
        assert_eq!(NodeId::parse(&id.to_string()).unwrap(), id);
        assert_eq!(NodeId::from(uuid), id);
    }

    #[test]
    fn deterministic_ids_are_useful_for_tests() {
        assert_eq!(NodeId::from_u128(42).get(), Uuid::from_u128(42));
        assert_eq!(EdgeId::from_u128(7).get(), Uuid::from_u128(7));
    }

    #[test]
    fn operation_id_keeps_actor_and_sequence() {
        let actor = ActorId::from_u128(7);
        let operation = OperationId::new(actor, 42);

        assert_eq!(operation.actor(), actor);
        assert_eq!(operation.sequence(), 42);
    }
}

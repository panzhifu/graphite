use serde::{Deserialize, Serialize};

use crate::{Action, Attributes, Principal};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Decision {
    Allow,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Policy {
    pub id: String,
    pub effect: Decision,
    /// All of these attributes must match the resource.
    pub resource: Attributes,
    /// All of these attributes must match the actor.
    pub actor: Attributes,
    pub actions: Vec<Action>,
}

impl Policy {
    pub fn matches(&self, actor: &Principal, resource: &Attributes, action: Action) -> bool {
        self.actions.contains(&action)
            && actor.attributes.satisfied_by(&self.actor)
            && resource.satisfied_by(&self.resource)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicySet {
    policies: Vec<Policy>,
}

impl PolicySet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, policy: Policy) {
        self.policies.push(policy);
    }

    /// Default deny: an explicit deny wins, otherwise an allow is required.
    pub fn evaluate(&self, actor: &Principal, resource: &Attributes, action: Action) -> Decision {
        let mut allowed = false;
        for policy in &self.policies {
            if policy.matches(actor, resource, action) {
                if policy.effect == Decision::Deny {
                    return Decision::Deny;
                }
                allowed = true;
            }
        }
        if allowed {
            Decision::Allow
        } else {
            Decision::Deny
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ActorId;
    use crate::AttrValue;

    fn actor_with(kind: crate::PrincipalKind, attrs: &[(&str, AttrValue)]) -> Principal {
        let mut principal = Principal::new(ActorId::from_u128(1), kind);
        for (key, value) in attrs {
            principal.attributes.insert(*key, value.clone());
        }
        principal
    }

    fn attrs(items: &[(&str, AttrValue)]) -> Attributes {
        let mut result = Attributes::new();
        for (key, value) in items {
            result.insert(*key, value.clone());
        }
        result
    }

    #[test]
    fn default_deny_without_matching_policy() {
        let engine = PolicySet::new();
        let actor = actor_with(crate::PrincipalKind::User, &[]);
        assert_eq!(
            engine.evaluate(&actor, &Attributes::new(), Action::Read),
            Decision::Deny
        );
    }

    #[test]
    fn explicit_allow_and_deny_priority() {
        let mut engine = PolicySet::new();
        engine.add(Policy {
            id: "allow-designers".into(),
            effect: Decision::Allow,
            resource: attrs(&[("sensitivity", AttrValue::Str("internal".into()))]),
            actor: attrs(&[("team", AttrValue::Str("design".into()))]),
            actions: vec![Action::Read],
        });
        engine.add(Policy {
            id: "deny-low-trust".into(),
            effect: Decision::Deny,
            resource: attrs(&[("sensitivity", AttrValue::Str("internal".into()))]),
            actor: attrs(&[("trust", AttrValue::Int(0))]),
            actions: vec![Action::Read],
        });

        let resource = attrs(&[("sensitivity", AttrValue::Str("internal".into()))]);
        let allowed = actor_with(
            crate::PrincipalKind::Agent,
            &[
                ("team", AttrValue::Str("design".into())),
                ("trust", AttrValue::Int(3)),
            ],
        );
        assert_eq!(
            engine.evaluate(&allowed, &resource, Action::Read),
            Decision::Allow
        );

        let denied = actor_with(
            crate::PrincipalKind::Agent,
            &[
                ("team", AttrValue::Str("design".into())),
                ("trust", AttrValue::Int(0)),
            ],
        );
        assert_eq!(
            engine.evaluate(&denied, &resource, Action::Read),
            Decision::Deny
        );
    }
}

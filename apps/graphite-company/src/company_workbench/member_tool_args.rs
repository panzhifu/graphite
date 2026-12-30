//! Typed arguments for the corresponding company tool.

use pg_tool_runtime::NullableField;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum MemberArgs {
    Query(MemberQueryArgs),
    Recruit(MemberRecruitArgs),
    Update(MemberUpdateArgs),
    Dismiss(MemberDismissArgs),
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MemberQueryArgs {
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub employee_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MemberRecruitArgs {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<String>,
    #[serde(default, skip_serializing_if = "NullableField::is_missing")]
    #[schemars(with = "Option<String>")]
    pub acting: NullableField<String>,
    #[serde(default, skip_serializing_if = "NullableField::is_missing")]
    #[schemars(with = "Option<String>")]
    pub manager_id: NullableField<String>,
    #[serde(default, skip_serializing_if = "NullableField::is_missing")]
    #[schemars(with = "Option<String>")]
    pub department: NullableField<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_ids: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MemberUpdateArgs {
    pub employee_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_number: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<String>,
    #[serde(default, skip_serializing_if = "NullableField::is_missing")]
    #[schemars(with = "Option<String>")]
    pub acting: NullableField<String>,
    #[serde(default, skip_serializing_if = "NullableField::is_missing")]
    #[schemars(with = "Option<String>")]
    pub manager_id: NullableField<String>,
    #[serde(default, skip_serializing_if = "NullableField::is_missing")]
    #[schemars(with = "Option<String>")]
    pub department: NullableField<String>,
    #[serde(default, skip_serializing_if = "NullableField::is_missing")]
    #[schemars(with = "Option<Vec<String>>")]
    pub role_ids: NullableField<Vec<String>>,
    #[serde(default, skip_serializing_if = "NullableField::is_missing")]
    #[schemars(with = "Option<Vec<String>>")]
    pub skills: NullableField<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MemberDismissArgs {
    pub employee_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

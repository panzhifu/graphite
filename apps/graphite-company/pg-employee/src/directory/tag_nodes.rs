use graphite_company_model::{EmployeeTag, EmployeeTagKind, TagDefinition};
use pg_model::{AttrValue, Attributes, NodeTag};

use super::validate::tag_key;

const TAG_ID: &str = "company.tag_id";
const TAG_KIND: &str = "company.tag_kind";
const TAG_EVIDENCE: &str = "company.tag_evidence";

pub(crate) fn kind_code(kind: EmployeeTagKind) -> &'static str {
    match kind {
        EmployeeTagKind::Identity => "identity",
        EmployeeTagKind::Direction => "direction",
        EmployeeTagKind::Verified => "verified",
        EmployeeTagKind::Topic => "topic",
    }
}

fn parse_kind(value: &str) -> EmployeeTagKind {
    match value {
        "identity" => EmployeeTagKind::Identity,
        "direction" => EmployeeTagKind::Direction,
        "verified" => EmployeeTagKind::Verified,
        _ => EmployeeTagKind::Topic,
    }
}

pub(crate) fn decode(dictionary: &[TagDefinition], tags: &[NodeTag]) -> Vec<EmployeeTag> {
    tags.iter()
        .map(|tag| {
            let tag_id = tag
                .attributes
                .get(TAG_ID)
                .and_then(AttrValue::as_int)
                .or_else(|| {
                    let key = tag_key(&tag.name);
                    dictionary
                        .iter()
                        .find(|item| item.name_key == key)
                        .map(|item| item.id)
                })
                .unwrap_or(0);
            let kind = tag
                .attributes
                .get(TAG_KIND)
                .and_then(AttrValue::as_str)
                .map(parse_kind)
                .unwrap_or(EmployeeTagKind::Topic);
            let evidence = tag
                .attributes
                .get(TAG_EVIDENCE)
                .and_then(AttrValue::as_str)
                .map(str::to_owned);
            EmployeeTag {
                tag_id,
                name: tag.name.clone(),
                description: tag.description.clone(),
                kind,
                evidence,
            }
        })
        .collect()
}

pub(crate) fn encode(tags: &[EmployeeTag]) -> Vec<NodeTag> {
    tags.iter()
        .map(|tag| {
            let mut attributes = Attributes::new();
            attributes.insert(TAG_ID, AttrValue::Int(tag.tag_id));
            attributes.insert(TAG_KIND, AttrValue::Str(kind_code(tag.kind).into()));
            if let Some(evidence) = &tag.evidence {
                attributes.insert(TAG_EVIDENCE, AttrValue::Str(evidence.clone()));
            }
            NodeTag {
                name: tag.name.clone(),
                description: tag.description.clone(),
                attributes,
            }
        })
        .collect()
}

//! Minimal JSON Schema subset used to validate canonical tool outputs.
//!
//! The contract intentionally covers the keywords tools actually declare:
//! `type`, `properties`, `required`, `additionalProperties`, `items`, `enum`,
//! numeric bounds, string length bounds, `$ref`/`$defs` and the `allOf` /
//! `anyOf` / `oneOf` combinators emitted by `schemars`. Unsupported keywords
//! are ignored rather than silently widening validation.

use serde_json::Value;

pub fn validate_json(value: &Value, schema: &Value) -> Result<(), String> {
    validate(value, schema, schema)
}

pub(crate) fn validate_output(output: &str, schema: &Value) -> Result<(), String> {
    let schema_type = schema.get("type").and_then(Value::as_str);
    if schema_type.is_none()
        && schema.as_object().is_some_and(|o| o.is_empty())
        && schema.get("$ref").is_none()
        && schema.get("anyOf").is_none()
        && schema.get("oneOf").is_none()
        && schema.get("allOf").is_none()
    {
        return Ok(());
    }
    let value = if schema_type == Some("string")
        && schema.get("enum").is_none()
        && schema.get("$ref").is_none()
        && schema.get("anyOf").is_none()
        && schema.get("oneOf").is_none()
        && schema.get("allOf").is_none()
    {
        return validate_string(output, schema);
    } else {
        serde_json::from_str::<Value>(output)
            .map_err(|error| format!("canonical output must be valid JSON: {error}"))?
    };
    validate(&value, schema, schema)
}

fn validate_string(value: &str, schema: &Value) -> Result<(), String> {
    if let Some(expected) = schema.get("enum").and_then(Value::as_array)
        && !expected.iter().any(|item| item.as_str() == Some(value))
    {
        return Err(format!("output string `{value}` is not in enum"));
    }
    if let Some(min) = schema.get("minLength").and_then(Value::as_u64)
        && (value.chars().count() as u64) < min
    {
        return Err(format!("output string shorter than minLength {min}"));
    }
    if let Some(max) = schema.get("maxLength").and_then(Value::as_u64)
        && (value.chars().count() as u64) > max
    {
        return Err(format!("output string longer than maxLength {max}"));
    }
    Ok(())
}

fn matches_type(value: &Value, expected: &str) -> bool {
    match expected {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        "number" => value.is_number(),
        "integer" => value.is_i64() || value.is_u64(),
        "any" => true,
        _ => true,
    }
}

fn resolve_ref<'a>(root: &'a Value, reference: &str) -> Option<&'a Value> {
    let pointer = reference.strip_prefix('#')?;
    if pointer.is_empty() {
        return Some(root);
    }
    let mut current = root;
    for segment in pointer.trim_start_matches('/').split('/') {
        let segment = segment.replace("~1", "/").replace("~0", "~");
        current = current.get(segment.as_str())?;
    }
    Some(current)
}

fn validate(value: &Value, schema: &Value, root: &Value) -> Result<(), String> {
    let Some(object) = schema.as_object() else {
        return Ok(());
    };
    if let Some(reference) = object.get("$ref").and_then(Value::as_str) {
        let target = resolve_ref(root, reference)
            .ok_or_else(|| format!("output schema has unresolved $ref `{reference}`"))?;
        validate(value, target, root)?;
    }
    if let Some(all) = object.get("allOf").and_then(Value::as_array) {
        for sub in all {
            validate(value, sub, root)?;
        }
    }
    if let Some(any) = object.get("anyOf").and_then(Value::as_array)
        && !any.iter().any(|sub| validate(value, sub, root).is_ok())
    {
        return Err(format!(
            "output does not match anyOf schema (got {})",
            value_type(value)
        ));
    }
    if let Some(one) = object.get("oneOf").and_then(Value::as_array)
        && one
            .iter()
            .filter(|sub| validate(value, sub, root).is_ok())
            .count()
            != 1
    {
        return Err("output does not match exactly one oneOf schema".into());
    }
    if let Some(types) = object.get("type") {
        let allowed = match types {
            Value::String(text) => vec![text.as_str()],
            Value::Array(items) => items.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        };
        if !allowed.is_empty() && !allowed.iter().any(|kind| matches_type(value, kind)) {
            return Err(format!(
                "output type mismatch: expected one of {allowed:?}, got {}",
                value_type(value)
            ));
        }
    }
    if let Some(options) = object.get("enum").and_then(Value::as_array)
        && !options.iter().any(|option| option == value)
    {
        return Err("output is not in enum".into());
    }
    if let Some(number) = value.as_f64() {
        if let Some(min) = object.get("minimum").and_then(Value::as_f64)
            && number < min
        {
            return Err(format!("output is below minimum {min}"));
        }
        if let Some(max) = object.get("maximum").and_then(Value::as_f64)
            && number > max
        {
            return Err(format!("output is above maximum {max}"));
        }
    }
    if let Some(text) = value.as_str() {
        validate_string(text, schema)?;
    }
    if let Some(array) = value.as_array()
        && let Some(items) = object.get("items")
    {
        for item in array {
            validate(item, items, root)?;
        }
    }
    if let Some(map) = value.as_object() {
        if let Some(required) = object.get("required").and_then(Value::as_array) {
            for key in required.iter().filter_map(Value::as_str) {
                if !map.contains_key(key) {
                    return Err(format!("output missing required property `{key}`"));
                }
            }
        }
        let properties = object.get("properties").and_then(Value::as_object);
        if let Some(properties) = properties {
            for (key, item) in map {
                if let Some(property_schema) = properties.get(key) {
                    validate(item, property_schema, root)?;
                } else if object.get("additionalProperties") == Some(&Value::Bool(false)) {
                    return Err(format!("output has unexpected property `{key}`"));
                }
            }
        }
    }
    Ok(())
}

fn value_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) if number.is_i64() || number.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_string_and_object_outputs() {
        assert!(validate_output("any text", &json!({"type": "string"})).is_ok());
        let schema = json!({
            "type": "object",
            "required": ["ok"],
            "properties": {
                "ok": {"type": "boolean"},
                "count": {"type": "integer", "minimum": 0}
            },
            "additionalProperties": false
        });
        assert!(validate_output(r#"{"ok":true,"count":2}"#, &schema).is_ok());
        assert!(validate_output(r#"{"count":2}"#, &schema).is_err());
        assert!(validate_output(r#"{"ok":true,"extra":1}"#, &schema).is_err());
        assert!(validate_output(r#"{"ok":true,"count":-1}"#, &schema).is_err());
        assert!(validate_output("not json", &schema).is_err());
    }

    #[test]
    fn validates_json_values_for_input_schemas() {
        let schema = json!({"type": "object", "required": ["query"], "properties": {"query": {"type": "string"}}});
        assert!(validate_json(&json!({"query": "hello"}), &schema).is_ok());
        assert!(validate_json(&json!({}), &schema).is_err());
        assert!(validate_json(&json!({"query": 1}), &schema).is_err());
    }

    #[test]
    fn resolves_defs_refs_and_combinators() {
        let schema = json!({
            "$defs": {
                "Hit": {
                    "type": "object",
                    "required": ["path", "line"],
                    "properties": {
                        "path": {"type": "string"},
                        "line": {"type": "integer", "minimum": 1}
                    },
                    "additionalProperties": false
                }
            },
            "type": "object",
            "required": ["hits", "status"],
            "properties": {
                "hits": {"type": "array", "items": {"$ref": "#/$defs/Hit"}},
                "status": {
                    "anyOf": [
                        {"type": "string", "enum": ["ok"]},
                        {"type": "object", "required": ["error"]}
                    ]
                }
            },
            "additionalProperties": false
        });
        assert!(
            validate_output(
                r#"{"hits":[{"path":"a.rs","line":2}],"status":"ok"}"#,
                &schema
            )
            .is_ok()
        );
        assert!(validate_output(r#"{"hits":[{"path":"a.rs"}],"status":"ok"}"#, &schema).is_err());
        assert!(
            validate_output(
                r#"{"hits":[{"path":"a.rs","line":0}],"status":"ok"}"#,
                &schema
            )
            .is_err()
        );
        assert!(
            validate_output(
                r#"{"hits":[{"path":"a.rs","line":1,"extra":1}],"status":"ok"}"#,
                &schema
            )
            .is_err()
        );
        assert!(
            validate_output(
                r#"{"hits":[{"path":"a.rs","line":1}],"status":{"error":"x"}}"#,
                &schema
            )
            .is_ok()
        );
        let one_of = json!({
            "oneOf": [
                {"type": "object", "required": ["a"], "additionalProperties": false},
                {"type": "object", "required": ["b"], "additionalProperties": false}
            ]
        });
        assert!(validate_output(r#"{"a":1}"#, &one_of).is_ok());
        assert!(validate_output(r#"{"a":1,"b":2}"#, &one_of).is_err());
    }
}

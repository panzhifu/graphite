//! Value plumbing shared by transfer and execution.

use pg_model::{DataValue, Port, PortValues};

/// Build the initial input values of a node: every input port gets either an
/// explicit default value or `Null`. Outputs are absent until the node runs.
pub fn initial_inputs(ports: &[Port]) -> PortValues {
    let mut values = PortValues::new();
    for port in ports {
        if port.direction == pg_model::PortDirection::Input {
            let value = port
                .default_value
                .as_deref()
                .map(|default| DataValue::parse(default, &port.data_type))
                .unwrap_or(DataValue::Null);
            values.insert(&port.id, value);
        }
    }
    values
}

/// Copy an output value into the named input, checking port type compatibility.
/// Returns `false` when the port is missing or the types do not match.
pub fn assign_input(
    values: &mut PortValues,
    ports: &[Port],
    name: &str,
    value: &DataValue,
) -> bool {
    let Some(port) = ports
        .iter()
        .find(|port| port.id == name && port.direction == pg_model::PortDirection::Input)
    else {
        return false;
    };
    let compatible = match port.data_type.as_str() {
        "text" | "image" | "audio" | "video" => matches!(value, DataValue::Str(_)),
        "shot" => matches!(value, DataValue::Map(_)),
        _ => value.matches_type(&port.data_type),
    };
    if !compatible {
        return false;
    }
    values.insert(name, value.clone());
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_inputs_include_defaults_only_for_inputs() {
        let input = Port::new("in", pg_model::PortDirection::Input, "int");
        let output = Port::new("out", pg_model::PortDirection::Output, "int");
        let values = initial_inputs(&[input, output]);
        assert_eq!(values.get("in"), Some(&DataValue::Null));
        assert_eq!(values.get("out"), None);
    }

    #[test]
    fn assign_input_rejects_type_mismatch() {
        let mut values = PortValues::new();
        let input = Port::new("in", pg_model::PortDirection::Input, "int");
        assert!(!assign_input(
            &mut values,
            std::slice::from_ref(&input),
            "in",
            &DataValue::Str("no".into())
        ));
        assert!(assign_input(
            &mut values,
            &[input],
            "in",
            &DataValue::Int(1)
        ));
    }
}

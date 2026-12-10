//! Validador mínimo de JSON Schema para los argumentos de las tools.
//!
//! Soporta el subconjunto que usan nuestros esquemas: `type`, `enum`,
//! `const`, `required`, `properties`, `additionalProperties`, `items`,
//! `minItems`/`maxItems`, `minLength`/`maxLength`, `minimum`/`maximum`,
//! `anyOf`/`oneOf`. Los mensajes dicen qué campo falla y qué se esperaba,
//! pensados para que un modelo los corrija.

use serde_json::Value;

/// Valida `value` contra `schema`. `Err` lleva todos los fallos encontrados.
pub fn validate(schema: &Value, value: &Value) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    check(schema, value, "", &mut errors);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn matches_type(expected: &str, value: &Value) -> bool {
    match expected {
        "number" => value.is_number(),
        "integer" => {
            value.is_i64()
                || value.is_u64()
                || value.as_f64().map(|f| f.fract() == 0.0).unwrap_or(false)
        }
        other => type_name(value) == other,
    }
}

fn label(path: &str) -> String {
    if path.is_empty() {
        "arguments".to_string()
    } else {
        format!("'{path}'")
    }
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

fn check(schema: &Value, value: &Value, path: &str, errors: &mut Vec<String>) {
    let Some(schema) = schema.as_object() else {
        return;
    };

    if let Some(expected) = schema.get("type") {
        let names: Vec<&str> = match expected {
            Value::String(s) => vec![s.as_str()],
            Value::Array(items) => items.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        };
        if !names.is_empty() && !names.iter().any(|n| matches_type(n, value)) {
            errors.push(format!(
                "{} must be of type {}, got {}",
                label(path),
                names.join(" or "),
                type_name(value)
            ));
            return;
        }
    }

    if let Some(options) = schema.get("enum").and_then(Value::as_array) {
        if !options.contains(value) {
            let list: Vec<String> = options.iter().map(Value::to_string).collect();
            errors.push(format!(
                "{} must be one of [{}], got {}",
                label(path),
                list.join(", "),
                value
            ));
        }
    }
    if let Some(expected) = schema.get("const") {
        if expected != value {
            errors.push(format!("{} must be {}", label(path), expected));
        }
    }

    for key in ["anyOf", "oneOf"] {
        if let Some(options) = schema.get(key).and_then(Value::as_array) {
            let ok = options.iter().any(|option| {
                let mut sub = Vec::new();
                check(option, value, path, &mut sub);
                sub.is_empty()
            });
            if !ok {
                errors.push(format!(
                    "{} does not match any of the allowed shapes",
                    label(path)
                ));
            }
        }
    }

    match value {
        Value::Object(map) => {
            if let Some(required) = schema.get("required").and_then(Value::as_array) {
                for key in required.iter().filter_map(Value::as_str) {
                    if !map.contains_key(key) {
                        errors.push(format!(
                            "missing required field '{}'",
                            join(path, key)
                        ));
                    }
                }
            }
            let props = schema.get("properties").and_then(Value::as_object);
            if let Some(props) = props {
                for (key, sub) in props {
                    if let Some(child) = map.get(key) {
                        check(sub, child, &join(path, key), errors);
                    }
                }
            }
            if schema.get("additionalProperties") == Some(&Value::Bool(false)) {
                for key in map.keys() {
                    if props.map(|p| !p.contains_key(key)).unwrap_or(true) {
                        errors.push(format!("unknown field '{}'", join(path, key)));
                    }
                }
            }
        }
        Value::Array(items) => {
            if let Some(min) = schema.get("minItems").and_then(Value::as_u64) {
                if (items.len() as u64) < min {
                    errors.push(format!("{} needs at least {min} items", label(path)));
                }
            }
            if let Some(max) = schema.get("maxItems").and_then(Value::as_u64) {
                if (items.len() as u64) > max {
                    errors.push(format!("{} allows at most {max} items", label(path)));
                }
            }
            if let Some(sub) = schema.get("items") {
                for (index, item) in items.iter().enumerate() {
                    check(sub, item, &format!("{path}[{index}]"), errors);
                }
            }
        }
        Value::String(text) => {
            let len = text.chars().count() as u64;
            if let Some(min) = schema.get("minLength").and_then(Value::as_u64) {
                if len < min {
                    errors.push(format!("{} must have at least {min} characters", label(path)));
                }
            }
            if let Some(max) = schema.get("maxLength").and_then(Value::as_u64) {
                if len > max {
                    errors.push(format!("{} must have at most {max} characters", label(path)));
                }
            }
        }
        Value::Number(n) => {
            if let Some(f) = n.as_f64() {
                if let Some(min) = schema.get("minimum").and_then(Value::as_f64) {
                    if f < min {
                        errors.push(format!("{} must be >= {min}, got {f}", label(path)));
                    }
                }
                if let Some(max) = schema.get("maximum").and_then(Value::as_f64) {
                    if f > max {
                        errors.push(format!("{} must be <= {max}, got {f}", label(path)));
                    }
                }
            }
        }
        _ => {}
    }
}

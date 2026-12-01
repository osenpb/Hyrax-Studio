//! Lectura de respuestas de Redis que no tienen un tipo fijo (`Value`): texto, enteros y los pares clave-valor que
//! llegan como mapa (RESP3) o como lista plana (RESP2).

use redis::Value;

pub fn text(value: &Value) -> Option<String> {
    match value {
        Value::BulkString(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
        Value::SimpleString(s) => Some(s.clone()),
        Value::Int(n) => Some(n.to_string()),
        Value::Double(d) => Some(d.to_string()),
        _ => None,
    }
}

pub fn int(value: &Value) -> i64 {
    match value {
        Value::Int(n) => *n,
        other => text(other).and_then(|t| t.parse().ok()).unwrap_or(0),
    }
}

/// Los pares clave-valor de una respuesta, sea un mapa (RESP3) o una lista plana (RESP2).
pub fn pairs(value: &Value) -> Vec<(String, &Value)> {
    match value {
        Value::Map(entries) => entries.iter().filter_map(|(k, v)| text(k).map(|k| (k, v))).collect(),
        Value::Array(items) => items.chunks(2).filter(|c| c.len() == 2).filter_map(|c| text(&c[0]).map(|k| (k, &c[1]))).collect(),
        _ => Vec::new(),
    }
}

pub fn field<'a>(entries: &[(String, &'a Value)], name: &str) -> Option<&'a Value> {
    entries.iter().find(|(k, _)| k == name).map(|(_, v)| *v)
}

pub fn items(value: &Value) -> &[Value] {
    match value {
        Value::Array(items) | Value::Set(items) => items,
        _ => &[],
    }
}

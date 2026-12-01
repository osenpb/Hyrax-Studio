//! Ayuda en línea de las órdenes de Redis, a partir de `COMMAND DOCS` (Redis 7+). Solo lee.

use redis::Value;
use serde::Serialize;

use super::KvSession;

const MAX_DEPTH: usize = 6;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CommandHelp {
    pub name: String,
    pub summary: String,
    pub since: Option<String>,
    pub group: Option<String>,
    pub complexity: Option<String>,
    /// `GET key`, `SET key value [NX | XX] [GET]`…
    pub syntax: String,
}

fn text(value: &Value) -> Option<String> {
    match value {
        Value::BulkString(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
        Value::SimpleString(s) => Some(s.clone()),
        Value::Int(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Los pares clave-valor de una respuesta, sea un mapa (RESP3) o una lista plana (RESP2).
fn pairs(value: &Value) -> Vec<(String, &Value)> {
    match value {
        Value::Map(entries) => entries.iter().filter_map(|(k, v)| text(k).map(|k| (k, v))).collect(),
        Value::Array(items) => items.chunks(2).filter(|c| c.len() == 2).filter_map(|c| text(&c[0]).map(|k| (k, &c[1]))).collect(),
        _ => Vec::new(),
    }
}

fn field<'a>(entries: &[(String, &'a Value)], name: &str) -> Option<&'a Value> {
    entries.iter().find(|(k, _)| k == name).map(|(_, v)| *v)
}

fn items(value: &Value) -> &[Value] {
    match value {
        Value::Array(items) | Value::Set(items) => items,
        _ => &[],
    }
}

/// La sintaxis de un argumento tal como se escribe en la documentación de Redis.
fn argument(value: &Value, depth: usize) -> Option<String> {
    let entries = pairs(value);
    let name = field(&entries, "display_text").or_else(|| field(&entries, "name")).and_then(text)?;
    let kind = field(&entries, "type").and_then(text).unwrap_or_default();
    let token = field(&entries, "token").and_then(text);
    let flags: Vec<String> = field(&entries, "flags").map(|f| items(f).iter().filter_map(text).collect()).unwrap_or_default();
    let optional = flags.iter().any(|f| f == "optional");
    let multiple = flags.iter().any(|f| f == "multiple");
    let children = || -> Vec<String> {
        if depth >= MAX_DEPTH {
            return Vec::new();
        }
        field(&entries, "arguments").map(|a| items(a).iter().filter_map(|c| argument(c, depth + 1)).collect()).unwrap_or_default()
    };
    let mut body = match kind.as_str() {
        "pure-token" => token.clone().unwrap_or(name),
        "oneof" => format!("{}{}", token.as_ref().map(|t| format!("{t} ")).unwrap_or_default(), children().join(" | ")),
        "block" => format!("{}{}", token.as_ref().map(|t| format!("{t} ")).unwrap_or_default(), children().join(" ")),
        _ => match &token {
            Some(token) => format!("{token} {name}"),
            None => name,
        },
    };
    if multiple {
        body.push_str(" [...]");
    }
    Some(if optional { format!("[{body}]") } else { body })
}

/// Ayuda de una orden; falla con un mensaje claro si el servidor no la conoce o no soporta `COMMAND DOCS`.
pub async fn command_help(session: &KvSession, db: i64, name: &str) -> Result<CommandHelp, String> {
    let name = name.trim();
    if name.is_empty() || name.len() > 64 || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' || c == '|') {
        return Err("El nombre de la orden no es válido.".to_string());
    }
    let reply: Value = session.run(db, redis::cmd("COMMAND").arg("DOCS").arg(name)).await?;
    parse(name, &reply).ok_or_else(|| format!("Redis no tiene ayuda para «{name}»."))
}

pub fn parse(name: &str, reply: &Value) -> Option<CommandHelp> {
    let top = pairs(reply);
    let docs = pairs(top.first()?.1);
    let args: Vec<String> = field(&docs, "arguments").map(|a| items(a).iter().filter_map(|c| argument(c, 0)).collect()).unwrap_or_default();
    let upper = name.to_uppercase();
    let syntax = if args.is_empty() { upper.clone() } else { format!("{upper} {}", args.join(" ")) };
    Some(CommandHelp {
        name: upper,
        summary: field(&docs, "summary").and_then(text).unwrap_or_default(),
        since: field(&docs, "since").and_then(text),
        group: field(&docs, "group").and_then(text),
        complexity: field(&docs, "complexity").and_then(text),
        syntax,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(t: &str) -> Value {
        Value::BulkString(t.as_bytes().to_vec())
    }
    fn map(entries: Vec<(&str, Value)>) -> Value {
        Value::Map(entries.into_iter().map(|(k, v)| (s(k), v)).collect())
    }
    fn arg(name: &str, kind: &str, extra: Vec<(&str, Value)>) -> Value {
        let mut entries = vec![("name", s(name)), ("type", s(kind))];
        entries.extend(extra);
        map(entries)
    }

    #[test]
    fn the_syntax_marks_optional_alternatives_tokens_and_repeats() {
        let optional = || ("flags", Value::Array(vec![s("optional")]));
        let set = map(vec![(
            "set",
            map(vec![
                ("summary", s("Sets the string value of a key.")),
                ("since", s("1.0.0")),
                ("group", s("string")),
                (
                    "arguments",
                    Value::Array(vec![
                        arg("key", "key", vec![]),
                        arg("value", "string", vec![]),
                        arg(
                            "condition",
                            "oneof",
                            vec![
                                optional(),
                                ("arguments", Value::Array(vec![arg("nx", "pure-token", vec![("token", s("NX"))]), arg("xx", "pure-token", vec![("token", s("XX"))])])),
                            ],
                        ),
                        arg("seconds", "integer", vec![("token", s("EX")), optional()]),
                        arg("field", "string", vec![("flags", Value::Array(vec![s("multiple")]))]),
                    ]),
                ),
            ]),
        )]);
        let help = parse("set", &set).unwrap();
        assert_eq!(help.syntax, "SET key value [NX | XX] [EX seconds] field [...]");
        assert_eq!(help.summary, "Sets the string value of a key.");
        assert_eq!((help.since.as_deref(), help.group.as_deref()), (Some("1.0.0"), Some("string")));
    }

    #[test]
    fn the_flat_list_of_resp2_is_understood_and_an_unknown_command_gives_nothing() {
        let flat = Value::Array(vec![s("ping"), Value::Array(vec![s("summary"), s("Returns the liveliness response.")])]);
        let help = parse("ping", &flat).unwrap();
        assert_eq!(help.syntax, "PING");
        assert!(help.summary.starts_with("Returns"));
        assert!(parse("nope", &Value::Array(vec![])).is_none());
        assert!(parse("nope", &Value::Map(vec![])).is_none());
    }
}

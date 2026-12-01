//! Grupos de consumidores de un stream: lectura de `XINFO GROUPS`, `XINFO CONSUMERS` y `XPENDING`.
//! Los cambios (crear o borrar grupos, `XACK`…) van por `write::Mutation`, con la escritura habilitada.

use redis::Value;
use serde::Serialize;

use super::reply::{field, int, items, pairs, text};
use super::KvSession;

const MAX_PENDING: usize = 200;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GroupInfo {
    pub name: String,
    pub consumers: i64,
    pub pending: i64,
    pub last_delivered_id: String,
    /// Entradas leídas por el grupo y las que le faltan (solo Redis 7+).
    pub entries_read: Option<i64>,
    pub lag: Option<i64>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConsumerInfo {
    pub name: String,
    pub pending: i64,
    pub idle_ms: i64,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PendingEntry {
    pub id: String,
    pub consumer: String,
    pub idle_ms: i64,
    pub deliveries: i64,
}

fn opt_int(entries: &[(String, &Value)], name: &str) -> Option<i64> {
    match field(entries, name)? {
        Value::Nil => None,
        other => Some(int(other)),
    }
}

pub fn parse_groups(reply: &Value) -> Vec<GroupInfo> {
    items(reply)
        .iter()
        .map(|group| {
            let f = pairs(group);
            GroupInfo {
                name: field(&f, "name").and_then(text).unwrap_or_default(),
                consumers: opt_int(&f, "consumers").unwrap_or(0),
                pending: opt_int(&f, "pending").unwrap_or(0),
                last_delivered_id: field(&f, "last-delivered-id").and_then(text).unwrap_or_default(),
                entries_read: opt_int(&f, "entries-read"),
                lag: opt_int(&f, "lag"),
            }
        })
        .collect()
}

pub fn parse_consumers(reply: &Value) -> Vec<ConsumerInfo> {
    items(reply)
        .iter()
        .map(|consumer| {
            let f = pairs(consumer);
            ConsumerInfo {
                name: field(&f, "name").and_then(text).unwrap_or_default(),
                pending: opt_int(&f, "pending").unwrap_or(0),
                idle_ms: opt_int(&f, "idle").unwrap_or(0),
            }
        })
        .collect()
}

/// Respuesta extendida de `XPENDING`: lista de `[id, consumidor, ms inactivo, entregas]`.
pub fn parse_pending(reply: &Value) -> Vec<PendingEntry> {
    items(reply)
        .iter()
        .filter_map(|row| {
            let r = items(row);
            if r.len() < 4 {
                return None;
            }
            Some(PendingEntry { id: text(&r[0])?, consumer: text(&r[1]).unwrap_or_default(), idle_ms: int(&r[2]), deliveries: int(&r[3]) })
        })
        .collect()
}

pub async fn groups(session: &KvSession, db: i64, key: &[u8]) -> Result<Vec<GroupInfo>, String> {
    let reply: Value = session.run(db, redis::cmd("XINFO").arg("GROUPS").arg(key)).await?;
    Ok(parse_groups(&reply))
}

pub async fn consumers(session: &KvSession, db: i64, key: &[u8], group: &str) -> Result<Vec<ConsumerInfo>, String> {
    let reply: Value = session.run(db, redis::cmd("XINFO").arg("CONSUMERS").arg(key).arg(group)).await?;
    Ok(parse_consumers(&reply))
}

pub async fn pending(session: &KvSession, db: i64, key: &[u8], group: &str, count: usize) -> Result<Vec<PendingEntry>, String> {
    let n = count.clamp(1, MAX_PENDING);
    let reply: Value = session.run(db, redis::cmd("XPENDING").arg(key).arg(group).arg("-").arg("+").arg(n)).await?;
    Ok(parse_pending(&reply))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(t: &str) -> Value {
        Value::BulkString(t.as_bytes().to_vec())
    }

    #[test]
    fn groups_are_read_from_a_resp2_flat_list_with_and_without_lag() {
        let reply = Value::Array(vec![
            Value::Array(vec![s("name"), s("g1"), s("consumers"), Value::Int(2), s("pending"), Value::Int(5), s("last-delivered-id"), s("10-1"), s("entries-read"), Value::Int(8), s("lag"), Value::Int(3)]),
            Value::Array(vec![s("name"), s("g2"), s("consumers"), Value::Int(0), s("pending"), Value::Int(0), s("last-delivered-id"), s("0-0"), s("entries-read"), Value::Nil, s("lag"), Value::Nil]),
        ]);
        let groups = parse_groups(&reply);
        assert_eq!(groups.len(), 2);
        assert_eq!((groups[0].name.as_str(), groups[0].consumers, groups[0].pending, groups[0].last_delivered_id.as_str()), ("g1", 2, 5, "10-1"));
        assert_eq!((groups[0].entries_read, groups[0].lag), (Some(8), Some(3)));
        assert_eq!((groups[1].entries_read, groups[1].lag), (None, None));
        assert!(parse_groups(&Value::Nil).is_empty());
    }

    #[test]
    fn consumers_and_pending_entries_are_read() {
        let consumers = parse_consumers(&Value::Array(vec![Value::Array(vec![s("name"), s("c1"), s("pending"), Value::Int(2), s("idle"), Value::Int(1500)])]));
        assert_eq!(consumers, vec![ConsumerInfo { name: "c1".into(), pending: 2, idle_ms: 1500 }]);
        let pending = parse_pending(&Value::Array(vec![
            Value::Array(vec![s("5-0"), s("c1"), Value::Int(900), Value::Int(3)]),
            Value::Array(vec![s("incompleta")]),
        ]));
        assert_eq!(pending, vec![PendingEntry { id: "5-0".into(), consumer: "c1".into(), idle_ms: 900, deliveries: 3 }]);
    }
}

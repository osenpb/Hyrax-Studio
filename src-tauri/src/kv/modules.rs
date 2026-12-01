//! Tipos de los módulos de Redis Stack: RedisJSON, TimeSeries y los probabilísticos (Bloom, Cuckoo, Count-Min, Top-K,
//! t-digest), y la búsqueda de RediSearch. Todo lo de aquí **solo lee**; las escrituras (`JSON.SET`, `TS.ADD`) van por
//! `write::Mutation`, con la escritura habilitada.
//!
//! Estos tipos no existen sin el módulo cargado en el servidor: el visor solo llega aquí cuando `TYPE` devuelve uno de
//! sus nombres, así que no hace falta comprobar si el módulo está.

use redis::Value;
use serde::Serialize;

use super::browse::{KeyValue, Pair, MAX_STRING_BYTES};
use super::reply::{field, int, items, pairs, text};
use super::KvSession;

/// Cuántas muestras recientes de una serie se piden.
const SAMPLES: u32 = 200;
const MAX_INDEXES: usize = 50;
const MAX_SEARCH_LIMIT: u32 = 100;
const MAX_QUERY: usize = 2048;

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    pub ts: i64,
    pub value: f64,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SearchIndex {
    pub name: String,
    pub docs: u64,
    /// `HASH` o `JSON`: de qué tipo son los documentos que indexa.
    pub on: String,
    pub prefixes: Vec<String>,
    pub attributes: Vec<String>,
}

/// Cómo se llama en cristiano un tipo de módulo probabilístico, y qué orden da su información.
pub fn probabilistic(kind: &str) -> Option<(&'static str, &'static str)> {
    match kind {
        "MBbloom--" => Some(("Bloom", "BF.INFO")),
        "MBbloomCF" => Some(("Cuckoo", "CF.INFO")),
        "CMSk-TYPE" => Some(("Count-Min Sketch", "CMS.INFO")),
        "TopK-TYPE" => Some(("Top-K", "TOPK.INFO")),
        "TDIS-TYPE" => Some(("t-digest", "TDIGEST.INFO")),
        _ => None,
    }
}

/// Convierte la información de una orden `*.INFO` en pares legibles. Los valores anidados (listas) se unen con comas.
pub fn info_pairs(reply: &Value) -> Vec<Pair> {
    pairs(reply)
        .into_iter()
        .map(|(k, v)| {
            let value = match v {
                Value::Array(list) | Value::Set(list) => list.iter().filter_map(text).collect::<Vec<_>>().join(", "),
                Value::Nil => String::new(),
                other => text(other).unwrap_or_default(),
            };
            Pair { field: k, value }
        })
        .collect()
}

/// Las etiquetas de una serie: `[["room","kitchen"],…]` (RESP2) se muestran como `room=kitchen`.
fn series_info(reply: &Value) -> Vec<Pair> {
    let mut out = Vec::new();
    for (name, value) in pairs(reply) {
        let shown = match name.as_str() {
            "labels" => items(value)
                .iter()
                .map(|l| {
                    let kv = items(l);
                    format!("{}={}", kv.first().and_then(text).unwrap_or_default(), kv.get(1).and_then(text).unwrap_or_default())
                })
                .collect::<Vec<_>>()
                .join(", "),
            "rules" => items(value).len().to_string(),
            "chunks" => continue,
            _ => match value {
                Value::Nil => String::new(),
                other => text(other).unwrap_or_default(),
            },
        };
        out.push(Pair { field: name, value: shown });
    }
    out
}

pub fn parse_samples(reply: &Value) -> Vec<Sample> {
    items(reply)
        .iter()
        .filter_map(|pair| {
            let p = items(pair);
            Some(Sample { ts: int(p.first()?), value: p.get(1).and_then(text)?.parse().ok()? })
        })
        .collect()
}

/// Lee un valor de un tipo de módulo. Un tipo desconocido sigue como `Other`.
pub async fn read(session: &KvSession, db: i64, key: &[u8], kind: &str) -> Result<KeyValue, String> {
    match kind {
        "ReJSON-RL" => {
            let raw: Vec<u8> = session.run(db, redis::cmd("JSON.GET").arg(key)).await?;
            let bytes = raw.len() as u64;
            let truncated = raw.len() > MAX_STRING_BYTES;
            let shown = &raw[..raw.len().min(MAX_STRING_BYTES)];
            // Un corte en mitad de un carácter no estropea el texto.
            let text = match std::str::from_utf8(shown) {
                Ok(t) => t.to_string(),
                Err(e) if truncated && e.error_len().is_none() => String::from_utf8_lossy(&shown[..e.valid_up_to()]).into_owned(),
                Err(_) => String::from_utf8_lossy(shown).into_owned(),
            };
            let root: Option<Vec<String>> = session.run(db, redis::cmd("JSON.TYPE").arg(key).arg("$")).await.ok();
            let root = root.and_then(|r| r.into_iter().next()).unwrap_or_default();
            Ok(KeyValue::Json { text, bytes, truncated, root })
        }
        "TSDB-TYPE" => {
            let info: Value = session.run(db, redis::cmd("TS.INFO").arg(key)).await?;
            let info = series_info(&info);
            let total = info.iter().find(|p| p.field == "totalSamples").and_then(|p| p.value.parse().ok()).unwrap_or(0);
            let recent: Value = session.run(db, redis::cmd("TS.REVRANGE").arg(key).arg("-").arg("+").arg("COUNT").arg(SAMPLES)).await?;
            Ok(KeyValue::TimeSeries { info, samples: parse_samples(&recent), total })
        }
        other => match probabilistic(other) {
            Some((name, command)) => {
                let reply: Value = session.run(db, redis::cmd(command).arg(key)).await?;
                let top = if other == "TopK-TYPE" {
                    // Los elementos llegan como texto y sus recuentos como enteros: se leen como respuesta suelta.
                    let list: Value = session.run(db, redis::cmd("TOPK.LIST").arg(key).arg("WITHCOUNT")).await.unwrap_or(Value::Nil);
                    items(&list)
                        .chunks(2)
                        .filter(|c| c.len() == 2)
                        .map(|c| Pair { field: text(&c[0]).unwrap_or_default(), value: text(&c[1]).unwrap_or_default() })
                        .collect()
                } else {
                    Vec::new()
                };
                Ok(KeyValue::Probabilistic { name: name.to_string(), info: info_pairs(&reply), top })
            }
            None => Ok(KeyValue::Other { kind: other.to_string() }),
        },
    }
}

// ------------------------------------------------------------------------------------------------
// RediSearch
// ------------------------------------------------------------------------------------------------

/// `FT.INFO`: documentos, tipo de lo que indexa, prefijos y campos.
pub fn parse_index(name: &str, reply: &Value) -> SearchIndex {
    let f = pairs(reply);
    let docs = field(&f, "num_docs").and_then(text).and_then(|n| n.parse::<f64>().ok()).unwrap_or(0.0) as u64;
    let definition = field(&f, "index_definition").map(pairs).unwrap_or_default();
    let on = field(&definition, "key_type").and_then(text).unwrap_or_default();
    let prefixes = field(&definition, "prefixes").map(|p| items(p).iter().filter_map(text).collect()).unwrap_or_default();
    let attributes = field(&f, "attributes")
        .map(|a| {
            items(a)
                .iter()
                .map(|attr| {
                    // Cada atributo es una lista plana: identifier, nombre, tipo…
                    let flat: Vec<String> = items(attr).iter().filter_map(text).collect();
                    let value_of = |label: &str| flat.iter().position(|x| x == label).and_then(|i| flat.get(i + 1)).cloned();
                    match (value_of("attribute").or_else(|| value_of("identifier")), value_of("type")) {
                        (Some(n), Some(t)) => format!("{n} ({t})"),
                        (Some(n), None) => n,
                        _ => flat.join(" "),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    SearchIndex { name: name.to_string(), docs, on, prefixes, attributes }
}

pub async fn search_indexes(session: &KvSession) -> Result<Vec<SearchIndex>, String> {
    let names: Vec<String> = session.run(session.default_db, &redis::cmd("FT._LIST")).await?;
    let mut out = Vec::new();
    for name in names.into_iter().take(MAX_INDEXES) {
        let info: Value = session.run(session.default_db, redis::cmd("FT.INFO").arg(name.as_str())).await?;
        out.push(parse_index(&name, &info));
    }
    Ok(out)
}

/// Busca en un índice (`FT.SEARCH`, solo lectura) y devuelve la respuesta con el formato de `redis-cli`.
pub async fn search(session: &KvSession, db: i64, index: &str, query: &str, limit: u32) -> Result<String, String> {
    let index = index.trim();
    if index.is_empty() || index.len() > 256 {
        return Err("El nombre del índice no es válido.".to_string());
    }
    let query = query.trim();
    if query.is_empty() || query.len() > MAX_QUERY {
        return Err(format!("La consulta debe tener entre 1 y {MAX_QUERY} caracteres."));
    }
    let limit = limit.clamp(1, MAX_SEARCH_LIMIT);
    let reply: Value = session
        .run(db, redis::cmd("FT.SEARCH").arg(index).arg(query).arg("LIMIT").arg(0).arg(limit))
        .await?;
    Ok(super::console::format_value(&reply))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(t: &str) -> Value {
        Value::BulkString(t.as_bytes().to_vec())
    }

    #[test]
    fn module_types_are_named_and_unknown_ones_are_not() {
        assert_eq!(probabilistic("MBbloom--"), Some(("Bloom", "BF.INFO")));
        assert_eq!(probabilistic("TDIS-TYPE"), Some(("t-digest", "TDIGEST.INFO")));
        assert_eq!(probabilistic("ReJSON-RL"), None);
        assert_eq!(probabilistic("otra"), None);
    }

    #[test]
    fn info_replies_become_readable_pairs() {
        let reply = Value::Array(vec![s("Capacity"), Value::Int(1000), s("Size"), Value::Int(1480), s("filters"), Value::Array(vec![s("a"), s("b")])]);
        let info = info_pairs(&reply);
        assert_eq!(info.len(), 3);
        assert_eq!((info[0].field.as_str(), info[0].value.as_str()), ("Capacity", "1000"));
        assert_eq!(info[2].value, "a, b");
    }

    #[test]
    fn a_series_shows_labels_as_key_value_and_counts_rules() {
        let reply = Value::Array(vec![
            s("totalSamples"),
            Value::Int(3),
            s("labels"),
            Value::Array(vec![Value::Array(vec![s("room"), s("kitchen")]), Value::Array(vec![s("floor"), s("1")])]),
            s("rules"),
            Value::Array(vec![]),
            s("chunks"),
            Value::Array(vec![s("ignorado")]),
        ]);
        let info = series_info(&reply);
        let by = |n: &str| info.iter().find(|p| p.field == n).map(|p| p.value.clone());
        assert_eq!(by("totalSamples").as_deref(), Some("3"));
        assert_eq!(by("labels").as_deref(), Some("room=kitchen, floor=1"));
        assert_eq!(by("rules").as_deref(), Some("0"));
        assert_eq!(by("chunks"), None);
    }

    #[test]
    fn samples_are_parsed_and_broken_ones_skipped() {
        let reply = Value::Array(vec![
            Value::Array(vec![Value::Int(1700000060000), s("22.5")]),
            Value::Array(vec![Value::Int(1700000000000), Value::Double(21.0)]),
            Value::Array(vec![Value::Int(1)]),
            Value::Array(vec![Value::Int(2), s("no es un número")]),
        ]);
        let samples = parse_samples(&reply);
        assert_eq!(samples, vec![Sample { ts: 1700000060000, value: 22.5 }, Sample { ts: 1700000000000, value: 21.0 }]);
        assert!(parse_samples(&Value::Nil).is_empty());
    }

    #[test]
    fn a_search_index_summarises_documents_prefixes_and_fields() {
        let reply = Value::Array(vec![
            s("index_name"),
            s("idx"),
            s("index_definition"),
            Value::Array(vec![s("key_type"), s("HASH"), s("prefixes"), Value::Array(vec![s("doc:")])]),
            s("attributes"),
            Value::Array(vec![
                Value::Array(vec![s("identifier"), s("title"), s("attribute"), s("title"), s("type"), s("TEXT")]),
                Value::Array(vec![s("identifier"), s("price"), s("type"), s("NUMERIC")]),
            ]),
            s("num_docs"),
            s("12"),
        ]);
        let idx = parse_index("idx", &reply);
        assert_eq!((idx.docs, idx.on.as_str()), (12, "HASH"));
        assert_eq!(idx.prefixes, vec!["doc:"]);
        assert_eq!(idx.attributes, vec!["title (TEXT)", "price (NUMERIC)"]);
    }
}

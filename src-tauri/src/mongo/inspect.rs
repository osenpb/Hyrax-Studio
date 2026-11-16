//! Inspección de una colección en solo lectura: índices con su tamaño y uso, y estadísticas de almacenamiento.
//! Los índices salen de `listIndexes`; el tamaño, de `$collStats`, y el uso, de `$indexStats`. Estos dos
//! últimos son datos de ayuda: si el servidor no los entrega (una vista, falta de permisos), se omiten.

use futures_util::TryStreamExt;
use mongodb::bson::{doc, Bson, Document};
use mongodb::Client;
use serde::Serialize;

use super::query;

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct IndexKey {
    pub field: String,
    /// `1`, `-1`, `text`, `2dsphere`, `hashed`…
    pub direction: String,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct IndexInfo {
    pub name: String,
    pub keys: Vec<IndexKey>,
    pub unique: bool,
    pub sparse: bool,
    pub ttl_seconds: Option<i64>,
    /// Filtro parcial como JSON extendido canónico.
    pub partial_filter: Option<String>,
    pub size_bytes: Option<u64>,
    /// Veces que el servidor ha usado el índice desde `since`.
    pub accesses: Option<u64>,
    pub since: Option<String>,
}

#[derive(Serialize, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct CollectionStats {
    pub documents: Option<u64>,
    pub data_size: Option<u64>,
    pub avg_document_size: Option<u64>,
    pub storage_size: Option<u64>,
    pub total_index_size: Option<u64>,
    pub index_count: Option<u64>,
    pub capped: bool,
}

fn err(e: mongodb::error::Error) -> String {
    format!("MongoDB: {e}")
}

/// Entero sin signo desde cualquier tipo numérico de BSON (los contadores llegan como int, long o double).
pub fn as_u64(value: &Bson) -> Option<u64> {
    match value {
        Bson::Int32(n) => u64::try_from(*n).ok(),
        Bson::Int64(n) => u64::try_from(*n).ok(),
        Bson::Double(n) if n.is_finite() && *n >= 0.0 => Some(*n as u64),
        _ => None,
    }
}

fn as_i64(value: &Bson) -> Option<i64> {
    match value {
        Bson::Int32(n) => Some(i64::from(*n)),
        Bson::Int64(n) => Some(*n),
        Bson::Double(n) if n.is_finite() => Some(*n as i64),
        _ => None,
    }
}

/// Dirección de un campo del índice como texto: `1`, `-1` o el nombre del tipo (`text`, `2dsphere`…).
pub fn direction_text(value: &Bson) -> String {
    match value {
        Bson::String(s) => s.clone(),
        other => as_i64(other).map(|n| n.to_string()).unwrap_or_else(|| other.to_string()),
    }
}

pub fn keys_of(key: &Document) -> Vec<IndexKey> {
    key.iter().map(|(field, dir)| IndexKey { field: field.clone(), direction: direction_text(dir) }).collect()
}

/// Un documento de `listIndexes` → `IndexInfo` (sin tamaño ni uso).
pub fn index_from(spec: &Document) -> Option<IndexInfo> {
    let name = spec.get_str("name").ok()?.to_string();
    let key = spec.get_document("key").ok()?;
    let flag = |k: &str| matches!(spec.get(k), Some(Bson::Boolean(true)));
    Some(IndexInfo {
        name,
        keys: keys_of(key),
        unique: flag("unique"),
        sparse: flag("sparse"),
        ttl_seconds: spec.get("expireAfterSeconds").and_then(as_i64),
        partial_filter: spec.get_document("partialFilterExpression").ok().map(|d| query::to_canonical(d.clone())),
        size_bytes: None,
        accesses: None,
        since: None,
    })
}

pub async fn indexes(client: &Client, database: &str, collection: &str) -> Result<Vec<IndexInfo>, String> {
    query::validate_database(database)?;
    query::validate_collection(collection)?;
    let db = client.database(database);
    let reply = db.run_command(doc! { "listIndexes": collection }).await.map_err(err)?;
    let batch = reply
        .get_document("cursor")
        .ok()
        .and_then(|c| c.get_array("firstBatch").ok())
        .ok_or_else(|| "MongoDB no devolvió la lista de índices.".to_string())?;
    let mut list: Vec<IndexInfo> = batch.iter().filter_map(|b| b.as_document()).filter_map(index_from).collect();

    let coll = db.collection::<Document>(collection);
    // tamaño por índice (best effort)
    if let Ok(mut cursor) = coll.aggregate(vec![doc! { "$collStats": { "storageStats": {} } }]).await {
        if let Ok(Some(stats)) = cursor.try_next().await {
            if let Some(sizes) = stats.get_document("storageStats").ok().and_then(|s| s.get_document("indexSizes").ok()) {
                for index in &mut list {
                    index.size_bytes = sizes.get(&index.name).and_then(as_u64);
                }
            }
        }
    }
    // uso por índice (best effort)
    if let Ok(mut cursor) = coll.aggregate(vec![doc! { "$indexStats": {} }]).await {
        while let Ok(Some(row)) = cursor.try_next().await {
            let Ok(name) = row.get_str("name") else { continue };
            let Some(index) = list.iter_mut().find(|i| i.name == name) else { continue };
            if let Ok(accesses) = row.get_document("accesses") {
                index.accesses = accesses.get("ops").and_then(as_u64);
                index.since = accesses.get_datetime("since").ok().and_then(|d| d.try_to_rfc3339_string().ok());
            }
        }
    }
    Ok(list)
}

/// Estadísticas de almacenamiento. Una vista no las tiene: se devuelven vacías.
pub async fn stats(client: &Client, database: &str, collection: &str) -> Result<CollectionStats, String> {
    query::validate_database(database)?;
    query::validate_collection(collection)?;
    let coll = client.database(database).collection::<Document>(collection);
    let mut cursor = match coll.aggregate(vec![doc! { "$collStats": { "storageStats": {} } }]).await {
        Ok(c) => c,
        Err(_) => return Ok(CollectionStats::default()),
    };
    let Ok(Some(row)) = cursor.try_next().await else {
        return Ok(CollectionStats::default());
    };
    let Ok(s) = row.get_document("storageStats") else {
        return Ok(CollectionStats::default());
    };
    let n = |k: &str| s.get(k).and_then(as_u64);
    Ok(CollectionStats {
        documents: n("count"),
        data_size: n("size"),
        avg_document_size: n("avgObjSize"),
        storage_size: n("storageSize"),
        total_index_size: n("totalIndexSize"),
        index_count: n("nindexes"),
        capped: matches!(s.get("capped"), Some(Bson::Boolean(true))),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_come_in_any_numeric_type() {
        assert_eq!(as_u64(&Bson::Int32(5)), Some(5));
        assert_eq!(as_u64(&Bson::Int64(1 << 40)), Some(1 << 40));
        assert_eq!(as_u64(&Bson::Double(12.0)), Some(12));
        assert_eq!(as_u64(&Bson::Int32(-1)), None);
        assert_eq!(as_u64(&Bson::Double(f64::NAN)), None);
        assert_eq!(as_u64(&Bson::String("1".into())), None);
    }

    #[test]
    fn index_specs_become_index_info() {
        let spec = doc! {
            "v": 2, "name": "email_1_created_-1", "key": { "email": 1, "created": -1 },
            "unique": true, "expireAfterSeconds": 3600_i64,
            "partialFilterExpression": { "active": true },
        };
        let i = index_from(&spec).unwrap();
        assert_eq!(i.name, "email_1_created_-1");
        assert_eq!(
            i.keys,
            vec![
                IndexKey { field: "email".into(), direction: "1".into() },
                IndexKey { field: "created".into(), direction: "-1".into() }
            ]
        );
        assert!(i.unique && !i.sparse);
        assert_eq!(i.ttl_seconds, Some(3600));
        assert!(i.partial_filter.unwrap().contains("active"));
    }

    #[test]
    fn special_index_types_keep_their_name() {
        let i = index_from(&doc! { "name": "t", "key": { "body": "text", "loc": "2dsphere", "h": "hashed" } }).unwrap();
        let dirs: Vec<_> = i.keys.iter().map(|k| k.direction.as_str()).collect();
        assert_eq!(dirs, ["text", "2dsphere", "hashed"]);
        assert!(index_from(&doc! { "name": "x" }).is_none());
    }
}

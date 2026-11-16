//! `explain` de una consulta `find` o de un pipeline de agregación. Con `queryPlanner` el servidor solo planifica;
//! con `executionStats` y `allPlansExecution` ejecuta la consulta (sin devolver documentos) para medirla.
//! Las entradas pasan por las mismas validaciones que las consultas normales.

use std::time::Duration;

use mongodb::bson::{doc, Document};
use mongodb::Client;

use super::query;

pub const VERBOSITIES: [&str; 3] = ["queryPlanner", "executionStats", "allPlansExecution"];

fn err(e: mongodb::error::Error) -> String {
    format!("MongoDB: {e}")
}

pub fn check_verbosity(verbosity: &str) -> Result<(), String> {
    if VERBOSITIES.contains(&verbosity) {
        Ok(())
    } else {
        Err("El nivel de detalle de explain debe ser queryPlanner, executionStats o allPlansExecution.".to_string())
    }
}

/// Comando `explain` de una consulta `find`.
#[allow(clippy::too_many_arguments)]
pub fn find_command(
    collection: &str,
    filter: Document,
    sort: Document,
    projection: Document,
    skip: u64,
    limit: Option<i64>,
    timeout: Duration,
    verbosity: &str,
) -> Document {
    let mut inner = doc! { "find": collection, "filter": filter };
    if !sort.is_empty() {
        inner.insert("sort", sort);
    }
    if !projection.is_empty() {
        inner.insert("projection", projection);
    }
    if skip > 0 {
        inner.insert("skip", query::clamp_skip(skip) as i64);
    }
    if let Some(n) = limit {
        inner.insert("limit", query::clamp_limit(n));
    }
    inner.insert("maxTimeMS", timeout.as_millis() as i64);
    doc! { "explain": inner, "verbosity": verbosity }
}

/// Comando `explain` de un pipeline de agregación.
pub fn aggregate_command(collection: &str, pipeline: Vec<Document>, timeout: Duration, verbosity: &str) -> Document {
    let inner = doc! {
        "aggregate": collection,
        "pipeline": pipeline,
        "cursor": {},
        "maxTimeMS": timeout.as_millis() as i64,
    };
    doc! { "explain": inner, "verbosity": verbosity }
}

#[allow(clippy::too_many_arguments)]
pub async fn explain_find(
    client: &Client,
    database: &str,
    collection: &str,
    filter: Document,
    sort: Document,
    projection: Document,
    skip: u64,
    limit: Option<i64>,
    timeout: Duration,
    verbosity: &str,
) -> Result<String, String> {
    query::validate_database(database)?;
    query::validate_collection(collection)?;
    query::validate_sort(&sort)?;
    check_verbosity(verbosity)?;
    let command = find_command(collection, filter, sort, projection, skip, limit, timeout, verbosity);
    let reply = client.database(database).run_command(command).await.map_err(err)?;
    Ok(query::to_canonical(reply))
}

pub async fn explain_aggregate(
    client: &Client,
    database: &str,
    collection: &str,
    pipeline: Vec<Document>,
    timeout: Duration,
    verbosity: &str,
) -> Result<String, String> {
    query::validate_database(database)?;
    query::validate_collection(collection)?;
    check_verbosity(verbosity)?;
    let command = aggregate_command(collection, pipeline, timeout, verbosity);
    let reply = client.database(database).run_command(command).await.map_err(err)?;
    Ok(query::to_canonical(reply))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_explain_command_carries_only_what_was_asked() {
        let c = find_command("people", doc! { "a": 1 }, doc! {}, doc! {}, 0, None, Duration::from_secs(5), "queryPlanner");
        let inner = c.get_document("explain").unwrap();
        assert_eq!(inner.get_str("find").unwrap(), "people");
        assert_eq!(inner.get_document("filter").unwrap(), &doc! { "a": 1 });
        assert!(!inner.contains_key("sort") && !inner.contains_key("projection"));
        assert!(!inner.contains_key("skip") && !inner.contains_key("limit"));
        assert_eq!(inner.get_i64("maxTimeMS").unwrap(), 5000);
        assert_eq!(c.get_str("verbosity").unwrap(), "queryPlanner");

        let full = find_command(
            "people",
            doc! {},
            doc! { "a": -1 },
            doc! { "a": 1 },
            10,
            Some(999),
            Duration::from_secs(1),
            "executionStats",
        );
        let inner = full.get_document("explain").unwrap();
        assert_eq!(inner.get_i64("skip").unwrap(), 10);
        assert_eq!(inner.get_i64("limit").unwrap(), query::MAX_LIMIT);
        assert!(inner.contains_key("sort") && inner.contains_key("projection"));
    }

    #[test]
    fn aggregate_explain_command_wraps_the_pipeline() {
        let c = aggregate_command("t", vec![doc! { "$match": { "a": 1 } }], Duration::from_secs(2), "executionStats");
        let inner = c.get_document("explain").unwrap();
        assert_eq!(inner.get_str("aggregate").unwrap(), "t");
        assert_eq!(inner.get_array("pipeline").unwrap().len(), 1);
        assert!(inner.contains_key("cursor"));
    }

    #[test]
    fn only_known_verbosity_levels_pass() {
        for v in VERBOSITIES {
            assert!(check_verbosity(v).is_ok());
        }
        assert!(check_verbosity("everything").is_err());
        assert!(check_verbosity("").is_err());
    }
}

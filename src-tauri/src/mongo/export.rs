//! Exportación de los documentos de una consulta a JSON, NDJSON o CSV. Se escribe en streaming (sin cargar todo en
//! memoria) y con un tope de documentos. JSON y NDJSON usan JSON extendido relajado, como Compass: números planos y
//! tipos como ObjectId o fecha envueltos. En CSV cada campo de primer nivel es una columna; los valores anidados
//! salen como JSON.

use std::path::PathBuf;
use std::time::Duration;

use futures_util::TryStreamExt;
use mongodb::bson::{Bson, Document};
use mongodb::Client;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncWrite, AsyncWriteExt, BufWriter};

use super::query;
use crate::export::csv_field;

/// Documentos máximos por archivo.
pub const MAX_DOCUMENTS: u64 = 1_000_000;
/// Columnas máximas de un CSV.
const MAX_COLUMNS: usize = 500;

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Json,
    Ndjson,
    Csv,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::Json => "json",
            Format::Ndjson => "ndjson",
            Format::Csv => "csv",
        }
    }
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ExportResult {
    pub documents: u64,
    /// Se llegó al tope y quedaron documentos sin exportar.
    pub truncated: bool,
}

fn io(e: std::io::Error) -> String {
    format!("No se pudo escribir el archivo: {e}")
}

fn err(e: mongodb::error::Error) -> String {
    format!("MongoDB: {e}")
}

pub fn validate_path(path: &str, format: Format) -> Result<PathBuf, String> {
    let target = PathBuf::from(path);
    if !target.is_absolute() {
        return Err("La ruta de exportación debe ser absoluta.".to_string());
    }
    let extension = format.extension();
    match target.extension().and_then(|e| e.to_str()) {
        Some(e) if e.eq_ignore_ascii_case(extension) => {}
        _ => return Err(format!("El archivo de destino debe terminar en .{extension}.")),
    }
    if target.is_dir() {
        return Err("La ruta de destino es una carpeta, no un archivo.".to_string());
    }
    match target.parent() {
        Some(dir) if dir.is_dir() => Ok(target),
        _ => Err("La carpeta de destino no existe.".to_string()),
    }
}

/// Texto de una celda de CSV: los valores simples tal cual y los anidados como JSON. `None` = celda vacía.
pub fn csv_cell(value: &Bson) -> Option<String> {
    match value {
        Bson::Null | Bson::Undefined => None,
        Bson::String(s) => Some(s.clone()),
        Bson::Boolean(b) => Some(b.to_string()),
        Bson::Int32(n) => Some(n.to_string()),
        Bson::Int64(n) => Some(n.to_string()),
        Bson::Double(n) => Some(n.to_string()),
        Bson::Decimal128(d) => Some(d.to_string()),
        Bson::ObjectId(o) => Some(o.to_hex()),
        Bson::DateTime(d) => Some(d.try_to_rfc3339_string().unwrap_or_else(|_| d.timestamp_millis().to_string())),
        other => Some(other.clone().into_relaxed_extjson().to_string()),
    }
}

/// Añade a `columns` los campos de primer nivel de `doc` que todavía no estén (`_id` siempre primero).
pub fn add_columns(columns: &mut Vec<String>, doc: &Document) {
    for key in doc.keys() {
        if columns.len() >= MAX_COLUMNS {
            return;
        }
        if !columns.iter().any(|c| c == key) {
            if key == "_id" {
                columns.insert(0, key.clone());
            } else {
                columns.push(key.clone());
            }
        }
    }
}

pub fn csv_line(columns: &[String], doc: &Document) -> String {
    let cells: Vec<String> = columns.iter().map(|c| csv_field(doc.get(c).and_then(csv_cell).as_deref())).collect();
    cells.join(",")
}

pub struct Query {
    pub filter: Document,
    pub sort: Document,
    pub projection: Document,
    pub timeout: Duration,
}

async fn cursor(
    client: &Client,
    database: &str,
    collection: &str,
    q: &Query,
) -> Result<mongodb::Cursor<Document>, String> {
    let coll = client.database(database).collection::<Document>(collection);
    let mut action = coll.find(q.filter.clone()).max_time(q.timeout).batch_size(500);
    if !q.sort.is_empty() {
        action = action.sort(q.sort.clone());
    }
    if !q.projection.is_empty() {
        action = action.projection(q.projection.clone());
    }
    action.await.map_err(err)
}

async fn write_all<W: AsyncWrite + Unpin>(
    client: &Client,
    database: &str,
    collection: &str,
    q: &Query,
    format: Format,
    out: &mut W,
) -> Result<ExportResult, String> {
    // El CSV necesita las columnas antes de escribir: una primera pasada junta los campos de todos los documentos.
    let mut columns: Vec<String> = Vec::new();
    if format == Format::Csv {
        let mut c = cursor(client, database, collection, q).await?;
        let mut seen = 0u64;
        while let Some(doc) = c.try_next().await.map_err(err)? {
            add_columns(&mut columns, &doc);
            seen += 1;
            if seen >= MAX_DOCUMENTS {
                break;
            }
        }
        let header: Vec<String> = columns.iter().map(|c| csv_field(Some(c))).collect();
        out.write_all(format!("{}\n", header.join(",")).as_bytes()).await.map_err(io)?;
    } else if format == Format::Json {
        out.write_all(b"[\n").await.map_err(io)?;
    }

    let mut c = cursor(client, database, collection, q).await?;
    let mut written = 0u64;
    let mut truncated = false;
    while let Some(doc) = c.try_next().await.map_err(err)? {
        if written >= MAX_DOCUMENTS {
            truncated = true;
            break;
        }
        match format {
            Format::Csv => out.write_all(format!("{}\n", csv_line(&columns, &doc)).as_bytes()).await.map_err(io)?,
            Format::Ndjson => {
                let line = Bson::Document(doc).into_relaxed_extjson().to_string();
                out.write_all(format!("{line}\n").as_bytes()).await.map_err(io)?;
            }
            Format::Json => {
                let text = serde_json::to_string_pretty(&Bson::Document(doc).into_relaxed_extjson()).map_err(|e| e.to_string())?;
                let sep = if written == 0 { "" } else { ",\n" };
                out.write_all(format!("{sep}{text}").as_bytes()).await.map_err(io)?;
            }
        }
        written += 1;
    }
    if format == Format::Json {
        out.write_all(b"\n]\n").await.map_err(io)?;
    }
    out.flush().await.map_err(io)?;
    Ok(ExportResult { documents: written, truncated })
}

#[allow(clippy::too_many_arguments)]
pub async fn export_find(
    client: &Client,
    database: &str,
    collection: &str,
    q: Query,
    format: Format,
    path: &str,
) -> Result<ExportResult, String> {
    query::validate_database(database)?;
    query::validate_collection(collection)?;
    query::validate_sort(&q.sort)?;
    let path = validate_path(path, format)?;
    let file = tokio::fs::File::create(&path).await.map_err(|e| format!("No se pudo crear el archivo: {e}"))?;
    let mut out = BufWriter::new(file);
    match write_all(client, database, collection, &q, format, &mut out).await {
        Ok(result) => Ok(result),
        Err(e) => {
            drop(out);
            let _ = tokio::fs::remove_file(&path).await;
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mongodb::bson::{doc, oid::ObjectId, DateTime};

    #[test]
    fn csv_cells_flatten_simple_values_and_keep_nested_ones_as_json() {
        assert_eq!(csv_cell(&Bson::Null), None);
        assert_eq!(csv_cell(&Bson::String("a,b".into())).as_deref(), Some("a,b"));
        assert_eq!(csv_cell(&Bson::Int32(5)).as_deref(), Some("5"));
        assert_eq!(csv_cell(&Bson::Int64(9_007_199_254_740_993)).as_deref(), Some("9007199254740993"));
        assert_eq!(csv_cell(&Bson::Boolean(true)).as_deref(), Some("true"));
        let id = ObjectId::parse_str("507f1f77bcf86cd799439011").unwrap();
        assert_eq!(csv_cell(&Bson::ObjectId(id)).as_deref(), Some("507f1f77bcf86cd799439011"));
        let d = DateTime::parse_rfc3339_str("2026-03-01T00:00:00Z").unwrap();
        assert!(csv_cell(&Bson::DateTime(d)).unwrap().starts_with("2026-03-01T00:00:00"));
        assert_eq!(csv_cell(&Bson::Array(vec![Bson::Int32(1), Bson::Int32(2)])).as_deref(), Some("[1,2]"));
        assert_eq!(csv_cell(&Bson::Document(doc! { "city": "Lima" })).as_deref(), Some(r#"{"city":"Lima"}"#));
    }

    #[test]
    fn columns_are_the_union_with_id_first() {
        let mut cols = Vec::new();
        add_columns(&mut cols, &doc! { "name": "Ana", "_id": 1 });
        add_columns(&mut cols, &doc! { "age": 3, "name": "Beto" });
        assert_eq!(cols, ["_id", "name", "age"]);
        let mut many = Vec::new();
        let wide: Document = (0..600).map(|i| (format!("f{i}"), Bson::Int32(i))).collect();
        add_columns(&mut many, &wide);
        assert_eq!(many.len(), MAX_COLUMNS);
    }

    #[test]
    fn csv_lines_follow_the_columns_and_quote_when_needed() {
        let cols = vec!["_id".to_string(), "name".to_string(), "note".to_string(), "missing".to_string()];
        let line = csv_line(&cols, &doc! { "_id": 1, "name": "Ana, la \"jefa\"", "note": Bson::Null, "extra": 9 });
        assert_eq!(line, "1,\"Ana, la \"\"jefa\"\"\",,");
    }

    #[test]
    fn export_paths_must_be_absolute_existing_and_match_the_format() {
        let dir = std::env::temp_dir();
        assert!(validate_path(dir.join("a.NDJSON").to_str().unwrap(), Format::Ndjson).is_ok());
        assert!(validate_path("relativo.json", Format::Json).unwrap_err().contains("absoluta"));
        assert!(validate_path(dir.join("a.json").to_str().unwrap(), Format::Csv).unwrap_err().contains(".csv"));
        assert!(validate_path(dir.join("a.exe").to_str().unwrap(), Format::Json).unwrap_err().contains(".json"));
        let missing = dir.join("hyrax-no-existe-mongo").join("a.csv");
        assert!(validate_path(missing.to_str().unwrap(), Format::Csv).unwrap_err().contains("no existe"));
    }
}

//! Escritura en MongoDB (fase M3): insertar, editar y borrar documentos, importar, índices y eliminar colecciones y
//! bases. La puerta de escritura (ventana de 10 minutos y confirmación en producción) está en `commands.rs`; aquí solo
//! hay validación y operaciones. No se ejecuta JavaScript: los documentos llegan como JSON extendido.

use std::collections::HashSet;

use futures_util::TryStreamExt;
use mongodb::bson::{doc, Bson, Document};
use mongodb::error::{ErrorKind, WriteFailure};
use mongodb::options::IndexOptions;
use mongodb::{Client, IndexModel};
use serde::{Deserialize, Serialize};

use super::query;

/// Peso máximo, en texto, de un documento que se escribe (el límite de MongoDB es 16 MB).
pub const MAX_DOC_TEXT: usize = 16 * 1024 * 1024;
/// Documentos que se insertan de una vez desde el editor.
pub const MAX_INSERT: usize = 1000;
pub const IMPORT_BATCH: usize = 1000;
pub const MAX_IMPORT_DOCS: usize = 1_000_000;
const SAMPLE: usize = 5;
const PROTECTED_DATABASES: [&str; 3] = ["admin", "local", "config"];

fn err(e: mongodb::error::Error) -> String {
    format!("MongoDB: {e}")
}

fn target(database: &str, collection: &str) -> Result<(), String> {
    query::validate_database(database)?;
    query::validate_collection(collection)
}

fn quote(name: &str) -> String {
    serde_json::Value::String(name.to_string()).to_string()
}

/// Un documento de texto (JSON extendido) listo para escribir.
pub fn parse_doc(text: &str, what: &str) -> Result<Document, String> {
    let d = query::parse_document_max(text, what, MAX_DOC_TEXT)?;
    if d.is_empty() && text.trim().is_empty() {
        return Err(format!("{what} está vacío."));
    }
    Ok(d)
}

/// Inserta documentos (en orden: se detiene en el primer error). Devuelve cuántos y la operación en mongosh.
pub async fn insert_documents(client: &Client, database: &str, collection: &str, docs: Vec<Document>) -> Result<(u64, String), String> {
    target(database, collection)?;
    if docs.is_empty() {
        return Err("No hay documentos que insertar.".to_string());
    }
    if docs.len() > MAX_INSERT {
        return Err(format!("Se pueden insertar como máximo {MAX_INSERT} documentos a la vez."));
    }
    let n = docs.len();
    let res = client.database(database).collection::<Document>(collection).insert_many(docs).await.map_err(err)?;
    Ok((res.inserted_ids.len() as u64, format!("db.{collection}.insertMany([… {n} documentos])")))
}

/// Reemplaza un documento si sigue igual que cuando se cargó (el filtro es el documento original completo).
pub async fn replace_document(
    client: &Client,
    database: &str,
    collection: &str,
    original: Document,
    mut replacement: Document,
) -> Result<String, String> {
    target(database, collection)?;
    let id = original.get("_id").cloned().ok_or_else(|| "El documento original no tiene _id.".to_string())?;
    match replacement.get("_id") {
        None => {
            let mut with_id = doc! { "_id": id.clone() };
            with_id.extend(replacement);
            replacement = with_id;
        }
        Some(new) if *new != id => return Err("No se puede cambiar el _id de un documento.".to_string()),
        _ => {}
    }
    let res = client
        .database(database)
        .collection::<Document>(collection)
        .replace_one(original, replacement)
        .await
        .map_err(err)?;
    if res.matched_count == 0 {
        return Err("El documento cambió o ya no existe (otra persona lo modificó). Actualiza la lista y repite el cambio.".to_string());
    }
    if res.modified_count == 0 {
        return Err("El documento no tiene cambios.".to_string());
    }
    Ok(format!("db.{collection}.replaceOne({{ _id: … }}, <documento>)"))
}

/// Borra un documento si sigue igual que cuando se cargó.
pub async fn delete_document(client: &Client, database: &str, collection: &str, original: Document) -> Result<String, String> {
    target(database, collection)?;
    if !original.contains_key("_id") {
        return Err("El documento original no tiene _id.".to_string());
    }
    let res = client.database(database).collection::<Document>(collection).delete_one(original).await.map_err(err)?;
    if res.deleted_count == 0 {
        return Err("El documento cambió o ya no existe. Actualiza la lista.".to_string());
    }
    Ok(format!("db.{collection}.deleteOne({{ _id: … }})"))
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ManyPreview {
    pub matching: u64,
    pub sample: Vec<String>,
}

/// Vista previa de un cambio masivo: cuántos documentos coinciden y unos pocos de ejemplo. No escribe.
pub async fn preview_many(client: &Client, database: &str, collection: &str, filter: Document) -> Result<ManyPreview, String> {
    target(database, collection)?;
    let coll = client.database(database).collection::<Document>(collection);
    let matching = coll.count_documents(filter.clone()).await.map_err(err)?;
    let mut cursor = coll.find(filter).limit(SAMPLE as i64).await.map_err(err)?;
    let mut sample = Vec::new();
    while let Some(d) = cursor.try_next().await.map_err(err)? {
        sample.push(query::to_canonical(d));
    }
    Ok(ManyPreview { matching, sample })
}

async fn expect_count(coll: &mongodb::Collection<Document>, filter: &Document, expected: u64) -> Result<(), String> {
    let now = coll.count_documents(filter.clone()).await.map_err(err)?;
    if now != expected {
        return Err(format!("Ahora coinciden {now} documentos y la vista previa mostraba {expected}. Vuelve a previsualizar."));
    }
    Ok(())
}

pub async fn delete_many(client: &Client, database: &str, collection: &str, filter: Document, expected: u64) -> Result<(u64, String), String> {
    target(database, collection)?;
    let coll = client.database(database).collection::<Document>(collection);
    expect_count(&coll, &filter, expected).await?;
    let res = coll.delete_many(filter).await.map_err(err)?;
    Ok((res.deleted_count, format!("db.{collection}.deleteMany(<filter>)")))
}

/// El cambio masivo solo admite operadores de actualización (`$set`, `$unset`, `$inc`…), no pipelines ni reemplazos.
pub fn validate_update(update: &Document) -> Result<(), String> {
    if update.is_empty() {
        return Err("La actualización está vacía. Usa operadores como { \"$set\": { \"campo\": 1 } }.".to_string());
    }
    if let Some(k) = update.keys().find(|k| !k.starts_with('$')) {
        return Err(format!("La actualización debe usar solo operadores ($set, $inc…); «{k}» no lo es."));
    }
    Ok(())
}

pub async fn update_many(
    client: &Client,
    database: &str,
    collection: &str,
    filter: Document,
    update: Document,
    expected: u64,
) -> Result<(u64, String), String> {
    target(database, collection)?;
    validate_update(&update)?;
    let coll = client.database(database).collection::<Document>(collection);
    expect_count(&coll, &filter, expected).await?;
    let res = coll.update_many(filter, update).await.map_err(err)?;
    Ok((res.modified_count, format!("db.{collection}.updateMany(<filter>, <update>)")))
}

pub async fn drop_collection(client: &Client, database: &str, collection: &str) -> Result<String, String> {
    target(database, collection)?;
    client.database(database).collection::<Document>(collection).drop().await.map_err(err)?;
    Ok(format!("db.{collection}.drop()"))
}

pub async fn drop_database(client: &Client, database: &str) -> Result<String, String> {
    query::validate_database(database)?;
    if PROTECTED_DATABASES.contains(&database) {
        return Err(format!("La base «{database}» es del sistema y no se puede eliminar desde Hyrax."));
    }
    client.database(database).drop().await.map_err(err)?;
    Ok("db.dropDatabase()".to_string())
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct IndexSpec {
    /// Claves como JSON: `{ "campo": 1 }`.
    pub keys: String,
    pub name: Option<String>,
    #[serde(default)]
    pub unique: bool,
    #[serde(default)]
    pub sparse: bool,
    pub ttl_seconds: Option<i64>,
    /// Filtro parcial como JSON (opcional).
    pub partial_filter: Option<String>,
}

fn valid_direction(v: &Bson) -> bool {
    match v {
        Bson::Int32(n) => *n == 1 || *n == -1,
        Bson::Int64(n) => *n == 1 || *n == -1,
        Bson::Double(n) => *n == 1.0 || *n == -1.0,
        Bson::String(s) => matches!(s.as_str(), "text" | "2dsphere" | "2d" | "hashed"),
        _ => false,
    }
}

pub async fn create_index(client: &Client, database: &str, collection: &str, spec: IndexSpec) -> Result<(String, String), String> {
    target(database, collection)?;
    let keys = query::parse_document(&spec.keys, "Las claves del índice")?;
    if keys.is_empty() {
        return Err("El índice necesita al menos un campo.".to_string());
    }
    if let Some((f, _)) = keys.iter().find(|(_, v)| !valid_direction(v)) {
        return Err(format!("El campo «{f}» debe ser 1, -1, \"text\", \"2dsphere\", \"2d\" o \"hashed\"."));
    }
    if matches!(spec.ttl_seconds, Some(n) if n < 0) {
        return Err("El tiempo de vida (TTL) no puede ser negativo.".to_string());
    }
    let name = spec.name.as_deref().map(str::trim).filter(|n| !n.is_empty()).map(String::from);
    if let Some(n) = &name {
        if n.len() > 127 || n.contains('\0') || n == "_id_" {
            return Err("El nombre del índice no es válido.".to_string());
        }
    }
    let partial = match spec.partial_filter.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(text) => Some(query::parse_document(text, "El filtro parcial")?),
        None => None,
    };
    let options = IndexOptions::builder()
        .name(name)
        .unique(spec.unique.then_some(true))
        .sparse(spec.sparse.then_some(true))
        .expire_after(spec.ttl_seconds.map(|s| std::time::Duration::from_secs(s as u64)))
        .partial_filter_expression(partial)
        .build();
    let model = IndexModel::builder().keys(keys.clone()).options(options).build();
    let created = client.database(database).collection::<Document>(collection).create_index(model).await.map_err(err)?;
    Ok((created.index_name, format!("db.{collection}.createIndex({})", query::to_canonical(keys))))
}

pub async fn drop_index(client: &Client, database: &str, collection: &str, name: &str) -> Result<String, String> {
    target(database, collection)?;
    if name == "_id_" {
        return Err("El índice _id no se puede eliminar.".to_string());
    }
    client.database(database).collection::<Document>(collection).drop_index(name).await.map_err(err)?;
    Ok(format!("db.{collection}.dropIndex({})", quote(name)))
}

// ---------------------------------------------------------------- importación

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImportFormat {
    Ndjson,
    Json,
    Csv,
}

/// Registros de un CSV (RFC 4180): comillas, comillas dobles escapadas y saltos de línea dentro de un campo.
pub fn parse_csv(text: &str) -> Result<Vec<Vec<String>>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    let mut any = false;
    while let Some(c) = chars.next() {
        any = true;
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
                any = false;
            }
            _ => field.push(c),
        }
    }
    if quoted {
        return Err("El CSV tiene unas comillas sin cerrar.".to_string());
    }
    if any || !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows.retain(|r| !(r.len() == 1 && r[0].is_empty()));
    Ok(rows)
}

fn typed(value: &str, detect: bool) -> Bson {
    if !detect {
        return Bson::String(value.to_string());
    }
    let v = value.trim();
    if v.is_empty() {
        return Bson::Null;
    }
    match v {
        "true" => return Bson::Boolean(true),
        "false" => return Bson::Boolean(false),
        "null" => return Bson::Null,
        _ => {}
    }
    let plain = v.strip_prefix('-').unwrap_or(v);
    let digits = !plain.is_empty() && plain.chars().all(|c| c.is_ascii_digit()) && (plain == "0" || !plain.starts_with('0'));
    if digits {
        if let Ok(n) = v.parse::<i32>() {
            return Bson::Int32(n);
        }
        if let Ok(n) = v.parse::<i64>() {
            return Bson::Int64(n);
        }
    }
    if plain.contains('.') && !plain.starts_with('0') || plain.starts_with("0.") {
        if let Ok(f) = v.parse::<f64>() {
            if f.is_finite() {
                return Bson::Double(f);
            }
        }
    }
    Bson::String(value.to_string())
}

/// Convierte el contenido del archivo en documentos. Los errores indican la línea o el registro.
pub fn parse_import(text: &str, format: ImportFormat, detect_types: bool) -> Result<Vec<Document>, String> {
    let docs: Vec<Document> = match format {
        ImportFormat::Ndjson => {
            let mut out = Vec::new();
            for (i, line) in text.strip_prefix('\u{feff}').unwrap_or(text).lines().enumerate() {
                if line.trim().is_empty() {
                    continue;
                }
                out.push(parse_doc(line, &format!("La línea {}", i + 1))?);
                if out.len() > MAX_IMPORT_DOCS {
                    return Err(format!("El archivo tiene más de {MAX_IMPORT_DOCS} documentos."));
                }
            }
            out
        }
        ImportFormat::Json => {
            let value: serde_json::Value = serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(text))
                .map_err(|e| format!("El archivo no es JSON válido: {e}"))?;
            let items = match value {
                serde_json::Value::Array(a) => a,
                o @ serde_json::Value::Object(_) => vec![o],
                _ => return Err("El JSON debe ser un objeto o un arreglo de objetos.".to_string()),
            };
            if items.len() > MAX_IMPORT_DOCS {
                return Err(format!("El archivo tiene más de {MAX_IMPORT_DOCS} documentos."));
            }
            let mut out = Vec::with_capacity(items.len());
            for (i, item) in items.into_iter().enumerate() {
                if !item.is_object() {
                    return Err(format!("El elemento {} no es un objeto.", i + 1));
                }
                out.push(parse_doc(&item.to_string(), &format!("El elemento {}", i + 1))?);
            }
            out
        }
        ImportFormat::Csv => {
            let rows = parse_csv(text)?;
            let Some((header, body)) = rows.split_first() else {
                return Err("El CSV está vacío.".to_string());
            };
            let mut seen = HashSet::new();
            for h in header {
                if h.trim().is_empty() || h.starts_with('$') || h.contains('\0') {
                    return Err(format!("El encabezado «{h}» no es un nombre de campo válido."));
                }
                if !seen.insert(h.as_str()) {
                    return Err(format!("El encabezado «{h}» está repetido."));
                }
            }
            if body.len() > MAX_IMPORT_DOCS {
                return Err(format!("El archivo tiene más de {MAX_IMPORT_DOCS} documentos."));
            }
            body.iter()
                .enumerate()
                .map(|(i, r)| {
                    if r.len() != header.len() {
                        return Err(format!("El registro {} tiene {} columnas y el encabezado {}.", i + 2, r.len(), header.len()));
                    }
                    let mut d = Document::new();
                    for (h, v) in header.iter().zip(r) {
                        d.insert(h.clone(), typed(v, detect_types));
                    }
                    Ok(d)
                })
                .collect::<Result<_, _>>()?
        }
    };
    if docs.is_empty() {
        return Err("El archivo no tiene documentos.".to_string());
    }
    Ok(docs)
}

#[derive(Serialize, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub total: u64,
    /// Documentos escritos (0 en el ensayo).
    pub inserted: u64,
    /// Documentos que se escribirían (o que ya se escribieron).
    pub new: u64,
    /// Documentos cuyo `_id` ya existe o se repite en el archivo: se omiten.
    pub duplicates: u64,
    pub errors: Vec<String>,
    pub sample: Vec<String>,
    pub dry_run: bool,
}

async fn existing_ids(coll: &mongodb::Collection<Document>, ids: Vec<Bson>) -> Result<HashSet<String>, String> {
    let mut cursor = coll
        .find(doc! { "_id": { "$in": ids } })
        .projection(doc! { "_id": 1 })
        .await
        .map_err(err)?;
    let mut found = HashSet::new();
    while let Some(d) = cursor.try_next().await.map_err(err)? {
        if let Some(id) = d.get("_id") {
            found.insert(id.to_string());
        }
    }
    Ok(found)
}

/// Importa documentos. Con `dry_run` solo cuenta qué pasaría (cuántos son nuevos y cuántos repiten `_id`).
pub async fn import(
    client: &Client,
    database: &str,
    collection: &str,
    docs: Vec<Document>,
    dry_run: bool,
) -> Result<ImportReport, String> {
    target(database, collection)?;
    let coll = client.database(database).collection::<Document>(collection);
    let mut report = ImportReport { total: docs.len() as u64, dry_run, ..Default::default() };
    report.sample = docs.iter().take(SAMPLE).cloned().map(query::to_canonical).collect();
    let mut seen: HashSet<String> = HashSet::new();
    for batch in docs.chunks(IMPORT_BATCH) {
        // los repetidos dentro del archivo y los que ya existen en la colección se omiten
        let ids: Vec<Bson> = batch.iter().filter_map(|d| d.get("_id").cloned()).collect();
        let existing = if ids.is_empty() { HashSet::new() } else { existing_ids(&coll, ids).await? };
        let mut fresh = Vec::new();
        for d in batch {
            if let Some(id) = d.get("_id") {
                let key = id.to_string();
                if existing.contains(&key) || !seen.insert(key) {
                    report.duplicates += 1;
                    continue;
                }
            }
            fresh.push(d.clone());
        }
        report.new += fresh.len() as u64;
        if dry_run || fresh.is_empty() {
            continue;
        }
        match coll.insert_many(fresh.clone()).ordered(false).await {
            Ok(r) => report.inserted += r.inserted_ids.len() as u64,
            Err(e) => {
                let failed = match &*e.kind {
                    ErrorKind::InsertMany(f) => f.write_errors.as_ref().map(|w| w.len()).unwrap_or(0),
                    ErrorKind::Write(WriteFailure::WriteError(_)) => 1,
                    _ => return Err(err(e)),
                };
                if let ErrorKind::InsertMany(f) = &*e.kind {
                    for w in f.write_errors.iter().flatten().take(5 - report.errors.len().min(5)) {
                        report.errors.push(w.message.clone());
                    }
                }
                report.inserted += (fresh.len() - failed) as u64;
                report.new -= failed as u64;
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_handles_quotes_newlines_and_bom() {
        let rows = parse_csv("\u{feff}a,b\r\n1,\"x, \"\"y\"\"\"\r\n2,\"l1\nl2\"\r\n\r\n").unwrap();
        assert_eq!(rows, vec![vec!["a", "b"], vec!["1", "x, \"y\""], vec!["2", "l1\nl2"]]);
        assert!(parse_csv("a\n\"x").is_err());
    }

    #[test]
    fn imports_parse_each_format_and_report_the_position_of_errors() {
        let nd = parse_import("{\"a\":1}\n\n{\"a\":{\"$numberLong\":\"5\"}}\n", ImportFormat::Ndjson, false).unwrap();
        assert_eq!(nd.len(), 2);
        assert_eq!(nd[1].get("a"), Some(&Bson::Int64(5)));
        assert!(parse_import("{\"a\":1}\nno json", ImportFormat::Ndjson, false).unwrap_err().contains("línea 2"));
        assert_eq!(parse_import("[{\"a\":1},{\"a\":2}]", ImportFormat::Json, false).unwrap().len(), 2);
        assert_eq!(parse_import("{\"a\":1}", ImportFormat::Json, false).unwrap().len(), 1);
        assert!(parse_import("[1]", ImportFormat::Json, false).unwrap_err().contains("elemento 1"));
        assert!(parse_import("[]", ImportFormat::Json, false).is_err());
        assert!(parse_import("{\"$where\":\"1\"}", ImportFormat::Json, false).is_err());
    }

    #[test]
    fn csv_types_are_detected_only_when_asked() {
        let text = "n,f,b,s,z,e\n7,1.5,true,hola,007,\n";
        let plain = parse_import(text, ImportFormat::Csv, false).unwrap();
        assert_eq!(plain[0].get("n"), Some(&Bson::String("7".into())));
        let d = &parse_import(text, ImportFormat::Csv, true).unwrap()[0];
        assert_eq!(d.get("n"), Some(&Bson::Int32(7)));
        assert_eq!(d.get("f"), Some(&Bson::Double(1.5)));
        assert_eq!(d.get("b"), Some(&Bson::Boolean(true)));
        assert_eq!(d.get("s"), Some(&Bson::String("hola".into())));
        assert_eq!(d.get("z"), Some(&Bson::String("007".into())));
        assert_eq!(d.get("e"), Some(&Bson::Null));
        assert!(parse_import("a,a\n1,2", ImportFormat::Csv, false).unwrap_err().contains("repetido"));
        assert!(parse_import("a,b\n1", ImportFormat::Csv, false).unwrap_err().contains("registro 2"));
        assert!(parse_import("$a\n1", ImportFormat::Csv, false).is_err());
    }

    #[test]
    fn updates_must_be_operator_documents() {
        assert!(validate_update(&doc! { "$set": { "a": 1 } }).is_ok());
        assert!(validate_update(&doc! {}).is_err());
        assert!(validate_update(&doc! { "a": 1 }).is_err());
    }

    /// Necesita un `mongod` desechable (`HYRAX_MONGO_TEST_HOST` y `HYRAX_MONGO_TEST_PORT`); usa la base `hyrax_write_test`.
    #[tokio::test]
    #[ignore = "necesita un mongod desechable"]
    async fn writes_against_a_real_server() {
        let var = |n: &str| std::env::var(n).unwrap_or_else(|_| panic!("falta {n}"));
        let client = Client::with_uri_str(format!("mongodb://{}:{}", var("HYRAX_MONGO_TEST_HOST"), var("HYRAX_MONGO_TEST_PORT")))
            .await
            .unwrap();
        let db = "hyrax_write_test";
        client.database(db).drop().await.unwrap();
        let coll = client.database(db).collection::<Document>("c");

        let (n, _) = insert_documents(&client, db, "c", vec![doc! {"_id": 1, "a": "x"}, doc! {"_id": 2, "a": "y"}, doc! {"_id": 3, "a": "z"}])
            .await
            .unwrap();
        assert_eq!(n, 3);
        assert!(insert_documents(&client, db, "c", vec![doc! {"_id": 1}]).await.is_err());

        // edición con control de cambios concurrentes
        replace_document(&client, db, "c", doc! {"_id": 1, "a": "x"}, doc! {"a": "nuevo"}).await.unwrap();
        assert_eq!(coll.find_one(doc! {"_id": 1}).await.unwrap().unwrap().get_str("a").unwrap(), "nuevo");
        let stale = replace_document(&client, db, "c", doc! {"_id": 1, "a": "x"}, doc! {"a": "otro"}).await.unwrap_err();
        assert!(stale.contains("cambió"), "{stale}");
        assert!(replace_document(&client, db, "c", doc! {"_id": 2, "a": "y"}, doc! {"_id": 9, "a": "y"}).await.unwrap_err().contains("_id"));
        assert!(delete_document(&client, db, "c", doc! {"_id": 2, "a": "cambiado"}).await.is_err());
        delete_document(&client, db, "c", doc! {"_id": 2, "a": "y"}).await.unwrap();

        // cambios masivos con vista previa
        let p = preview_many(&client, db, "c", doc! {"_id": {"$gte": 1}}).await.unwrap();
        assert_eq!((p.matching, p.sample.len()), (2, 2));
        assert!(update_many(&client, db, "c", doc! {}, doc! {"$set": {"k": 1}}, 99).await.unwrap_err().contains("Vuelve a previsualizar"));
        let (m, _) = update_many(&client, db, "c", doc! {}, doc! {"$set": {"k": 1}}, 2).await.unwrap();
        assert_eq!(m, 2);
        let (d, _) = delete_many(&client, db, "c", doc! {"_id": 3}, 1).await.unwrap();
        assert_eq!(d, 1);

        // índices
        let (name, _) = create_index(
            &client,
            db,
            "c",
            IndexSpec { keys: "{\"a\":1}".into(), name: None, unique: true, sparse: false, ttl_seconds: None, partial_filter: None },
        )
        .await
        .unwrap();
        assert_eq!(name, "a_1");
        assert!(drop_index(&client, db, "c", "_id_").await.is_err());
        drop_index(&client, db, "c", &name).await.unwrap();

        // importación: ensayo, escritura y repetidos
        let docs = parse_import("{\"_id\":1,\"v\":1}\n{\"_id\":10,\"v\":2}\n{\"_id\":10,\"v\":3}\n{\"v\":4}\n", ImportFormat::Ndjson, false).unwrap();
        let dry = import(&client, db, "c", docs.clone(), true).await.unwrap();
        assert_eq!((dry.total, dry.new, dry.duplicates, dry.inserted), (4, 2, 2, 0));
        assert_eq!(coll.count_documents(doc! {}).await.unwrap(), 1);
        let real = import(&client, db, "c", docs, false).await.unwrap();
        assert_eq!((real.inserted, real.duplicates), (2, 2));
        assert_eq!(coll.count_documents(doc! {}).await.unwrap(), 3);

        // eliminar
        assert!(drop_database(&client, "admin").await.is_err());
        drop_collection(&client, db, "c").await.unwrap();
        drop_database(&client, db).await.unwrap();
    }
}

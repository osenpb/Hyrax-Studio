//! Exportar e importar claves de Redis como JSON legible.
//!
//! Formato (`hyrax-redis-export`, versión 1): una lista de claves con su tipo, su caducidad restante y su valor.
//! Los textos que no son UTF-8 (nombres de clave, campos, valores) viajan como `{"hex": "…"}`, así que **cualquier**
//! clave se exporta y se vuelve a importar idéntica. Sirve también para copiar claves de una base o de un servidor a otro:
//! se exporta de una conexión y se importa en la otra.
//!
//! Topes: como mucho `MAX_KEYS` claves, `MAX_ELEMENTS` elementos por clave y `MAX_EXPORT_BYTES` de archivo. Lo que
//! no cabe se **omite diciendo cuáles** (nunca se corta una clave a medias). Importar solo escribe con la escritura
//! habilitada; con `skip` no pisa las claves que ya existen y con `overwrite` las reemplaza por completo.

use std::collections::HashSet;

use redis::{Cmd, FromRedisValue};
use serde::{Deserialize, Serialize};

use super::KvSession;

pub const FORMAT: &str = "hyrax-redis-export";
pub const VERSION: u32 = 1;
pub const MAX_KEYS: usize = 10_000;
pub const MAX_ELEMENTS: u64 = 100_000;
/// Un poco menos que lo que el guardado de archivos admite (32 MB), para que el resultado siempre se pueda guardar.
pub const MAX_EXPORT_BYTES: usize = 24 * 1024 * 1024;
const MAX_NAME_BYTES: usize = 4096;
const CHUNK: usize = 500;
const SCAN_COUNT: u32 = 1000;
const MAX_SCAN_CALLS: usize = 2000;

/// Un texto que puede no ser UTF-8: el propio texto, o sus bytes en hexadecimal.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum Bytes {
    Text(String),
    Hex { hex: String },
}

impl Bytes {
    pub fn of(bytes: &[u8]) -> Bytes {
        match std::str::from_utf8(bytes) {
            Ok(text) => Bytes::Text(text.to_string()),
            Err(_) => Bytes::Hex { hex: super::hex_encode(bytes) },
        }
    }
    pub fn to_vec(&self) -> Result<Vec<u8>, String> {
        match self {
            Bytes::Text(text) => Ok(text.as_bytes().to_vec()),
            Bytes::Hex { hex } => super::hex_decode(hex),
        }
    }
}

/// Puntuación de un conjunto ordenado: un número, o `"+inf"` / `"-inf"` (JSON no tiene infinitos).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Score(pub f64);

impl Serialize for Score {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if self.0.is_finite() {
            s.serialize_f64(self.0)
        } else if self.0 > 0.0 {
            s.serialize_str("+inf")
        } else {
            s.serialize_str("-inf")
        }
    }
}

impl<'de> Deserialize<'de> for Score {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Number(f64),
            Text(String),
        }
        match Raw::deserialize(d)? {
            Raw::Number(n) if n.is_finite() => Ok(Score(n)),
            Raw::Number(_) => Err(serde::de::Error::custom("la puntuación no es válida")),
            Raw::Text(t) if t == "+inf" || t == "inf" => Ok(Score(f64::INFINITY)),
            Raw::Text(t) if t == "-inf" => Ok(Score(f64::NEG_INFINITY)),
            Raw::Text(_) => Err(serde::de::Error::custom("la puntuación no es válida")),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct StreamItem {
    pub id: String,
    pub fields: Vec<(Bytes, Bytes)>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Value {
    String { value: Bytes },
    Hash { fields: Vec<(Bytes, Bytes)> },
    List { items: Vec<Bytes> },
    Set { members: Vec<Bytes> },
    Zset { members: Vec<(Bytes, Score)> },
    Stream { entries: Vec<StreamItem> },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub key: Bytes,
    /// Milisegundos que le quedaban al exportar; `None` si no caduca.
    pub ttl_ms: Option<i64>,
    #[serde(flatten)]
    pub value: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Document {
    pub format: String,
    pub version: u32,
    #[serde(default)]
    pub db: Option<i64>,
    pub keys: Vec<Entry>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Skipped {
    pub key: String,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Exported {
    pub json: String,
    pub exported: usize,
    pub bytes: usize,
    /// Claves que no se pudieron exportar completas, con el motivo.
    pub skipped: Vec<Skipped>,
    /// Se llegó al tope de claves, de bytes o de viajes de `SCAN`: faltan claves.
    pub truncated: bool,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreview {
    pub keys: usize,
    /// Cuántas de esas claves ya existen en la base de destino.
    pub existing: usize,
    pub by_type: Vec<(String, usize)>,
    /// Entradas que no se pueden importar (con el motivo): colecciones vacías, caducidades no válidas…
    pub invalid: Vec<Skipped>,
    /// Claves que se importarían (las no válidas no cuentan).
    pub valid: usize,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Imported {
    pub imported: usize,
    pub skipped_existing: usize,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    Skip,
    Overwrite,
}

fn shown(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn type_name(value: &Value) -> &'static str {
    match value {
        Value::String { .. } => "string",
        Value::Hash { .. } => "hash",
        Value::List { .. } => "list",
        Value::Set { .. } => "set",
        Value::Zset { .. } => "zset",
        Value::Stream { .. } => "stream",
    }
}

fn pairs(flat: Vec<Vec<u8>>) -> Vec<(Bytes, Bytes)> {
    flat.chunks(2).filter(|c| c.len() == 2).map(|c| (Bytes::of(&c[0]), Bytes::of(&c[1]))).collect()
}

// ------------------------------------------------------------------------------------------------
// Exportar
// ------------------------------------------------------------------------------------------------

/// Cuántos elementos tiene la clave (para no leer una colección enorme entera).
fn length_command(kind: &str) -> Option<&'static str> {
    match kind {
        "hash" => Some("HLEN"),
        "list" => Some("LLEN"),
        "set" => Some("SCARD"),
        "zset" => Some("ZCARD"),
        "stream" => Some("XLEN"),
        _ => None,
    }
}

async fn read_value(session: &KvSession, db: i64, key: &[u8], kind: &str) -> Result<Value, String> {
    Ok(match kind {
        "string" => {
            let bytes: Vec<u8> = session.run(db, redis::cmd("GET").arg(key)).await?;
            Value::String { value: Bytes::of(&bytes) }
        }
        "hash" => {
            let flat: Vec<Vec<u8>> = session.run(db, redis::cmd("HGETALL").arg(key)).await?;
            Value::Hash { fields: pairs(flat) }
        }
        "list" => {
            let items: Vec<Vec<u8>> = session.run(db, redis::cmd("LRANGE").arg(key).arg(0).arg(-1)).await?;
            Value::List { items: items.iter().map(|i| Bytes::of(i)).collect() }
        }
        "set" => {
            let members: Vec<Vec<u8>> = session.run(db, redis::cmd("SMEMBERS").arg(key)).await?;
            Value::Set { members: members.iter().map(|m| Bytes::of(m)).collect() }
        }
        "zset" => {
            let members: Vec<(Vec<u8>, f64)> = session.run(db, redis::cmd("ZRANGE").arg(key).arg(0).arg(-1).arg("WITHSCORES")).await?;
            Value::Zset { members: members.into_iter().map(|(m, s)| (Bytes::of(&m), Score(s))).collect() }
        }
        "stream" => {
            let raw: Vec<(String, Vec<Vec<u8>>)> = session.run(db, redis::cmd("XRANGE").arg(key).arg("-").arg("+")).await?;
            Value::Stream { entries: raw.into_iter().map(|(id, f)| StreamItem { id, fields: pairs(f) }).collect() }
        }
        other => return Err(format!("El tipo «{other}» no se puede exportar.")),
    })
}

/// Exporta las claves que coinciden con `pattern` (vacío = todas) y, opcionalmente, un tipo.
pub async fn export(session: &KvSession, db: i64, pattern: &str, kind: Option<&str>) -> Result<Exported, String> {
    let pattern = pattern.trim();
    if pattern.len() > 512 {
        return Err("El patrón es demasiado largo (máximo 512 caracteres).".to_string());
    }
    if let Some(kind) = kind {
        if !["string", "list", "set", "zset", "hash", "stream"].contains(&kind) {
            return Err("Tipo de clave no válido.".to_string());
        }
    }
    let pattern = if pattern.is_empty() { "*" } else { pattern };
    let mut keys: Vec<Vec<u8>> = Vec::new();
    let mut seen: HashSet<Vec<u8>> = HashSet::new();
    let mut cursor: u64 = 0;
    let mut truncated = true;
    for _ in 0..MAX_SCAN_CALLS {
        let mut cmd = redis::cmd("SCAN");
        cmd.arg(cursor).arg("MATCH").arg(pattern).arg("COUNT").arg(SCAN_COUNT);
        if let Some(kind) = kind {
            cmd.arg("TYPE").arg(kind);
        }
        let (next, page): (u64, Vec<Vec<u8>>) = session.run(db, &cmd).await?;
        for key in page {
            if seen.insert(key.clone()) {
                keys.push(key);
            }
        }
        cursor = next;
        if cursor == 0 {
            truncated = false;
            break;
        }
        if keys.len() >= MAX_KEYS {
            break;
        }
    }
    if keys.len() > MAX_KEYS {
        keys.truncate(MAX_KEYS);
        truncated = true;
    }
    keys.sort();

    let mut entries: Vec<Entry> = Vec::new();
    let mut skipped: Vec<Skipped> = Vec::new();
    let mut size = 0usize;
    for batch in keys.chunks(CHUNK) {
        let mut pipe = redis::pipe();
        for key in batch {
            pipe.cmd("TYPE").arg(key.as_slice()).cmd("PTTL").arg(key.as_slice());
        }
        let answers: Vec<redis::Value> = session.run_pipeline(db, &pipe).await?;
        for (key, pair) in batch.iter().zip(answers.chunks(2)) {
            let kind = pair.first().and_then(|v| String::from_redis_value(v.clone()).ok()).unwrap_or_default();
            let ttl = pair.get(1).and_then(|v| i64::from_redis_value(v.clone()).ok()).unwrap_or(-1);
            if kind == "none" || kind.is_empty() {
                continue; // caducó mientras tanto
            }
            if ttl == -2 {
                continue;
            }
            if let Some(command) = length_command(&kind) {
                let length: u64 = session.run(db, redis::cmd(command).arg(key.as_slice())).await.unwrap_or(0);
                if length > MAX_ELEMENTS {
                    skipped.push(Skipped { key: shown(key), reason: format!("tiene {length} elementos (máximo {MAX_ELEMENTS})") });
                    continue;
                }
            }
            let value = match read_value(session, db, key, &kind).await {
                Ok(value) => value,
                Err(e) => {
                    skipped.push(Skipped { key: shown(key), reason: e });
                    continue;
                }
            };
            let entry = Entry { key: Bytes::of(key), ttl_ms: (ttl >= 0).then_some(ttl), value };
            let approx = serde_json::to_string(&entry).map(|s| s.len()).unwrap_or(0) + 1;
            if size + approx > MAX_EXPORT_BYTES {
                truncated = true;
                skipped.push(Skipped { key: shown(key), reason: "el archivo llegó al tope de tamaño".to_string() });
                continue;
            }
            size += approx;
            entries.push(entry);
        }
    }
    let document = Document { format: FORMAT.to_string(), version: VERSION, db: Some(db), keys: entries };
    let json = serde_json::to_string_pretty(&document).map_err(|e| e.to_string())?;
    Ok(Exported { exported: document.keys.len(), bytes: json.len(), json, skipped, truncated })
}

// ------------------------------------------------------------------------------------------------
// Importar
// ------------------------------------------------------------------------------------------------

/// Lee y valida un archivo exportado. No habla con el servidor.
pub fn parse(json: &str) -> Result<Document, String> {
    if json.len() > 64 * 1024 * 1024 {
        return Err("El archivo es demasiado grande (máximo 64 MB).".to_string());
    }
    let document: Document = serde_json::from_str(json).map_err(|e| format!("El archivo no es una exportación de Hyrax: {e}"))?;
    if document.format != FORMAT {
        return Err("El archivo no es una exportación de claves de Redis de Hyrax.".to_string());
    }
    if document.version != VERSION {
        return Err(format!("La versión {} del formato no está soportada (se esperaba la {VERSION}).", document.version));
    }
    if document.keys.len() > MAX_KEYS {
        return Err(format!("El archivo tiene {} claves; se importan como mucho {MAX_KEYS} de una vez.", document.keys.len()));
    }
    Ok(document)
}

fn check_entry(entry: &Entry) -> Result<(), String> {
    let key = entry.key.to_vec()?;
    if key.is_empty() {
        return Err("el nombre de la clave está vacío".to_string());
    }
    if key.len() > MAX_NAME_BYTES {
        return Err("el nombre de la clave es demasiado largo".to_string());
    }
    if let Some(ttl) = entry.ttl_ms {
        if ttl <= 0 {
            return Err("la caducidad no es válida (debe ser mayor que 0)".to_string());
        }
    }
    let count = match &entry.value {
        Value::String { value } => {
            value.to_vec()?;
            1
        }
        Value::Hash { fields } => fields.len(),
        Value::List { items } => items.len(),
        Value::Set { members } => members.len(),
        Value::Zset { members } => members.len(),
        Value::Stream { entries } => entries.len(),
    };
    if count == 0 {
        return Err("la colección está vacía (Redis no guarda colecciones vacías)".to_string());
    }
    if count as u64 > MAX_ELEMENTS {
        return Err(format!("tiene {count} elementos (máximo {MAX_ELEMENTS})"));
    }
    // Comprueba que todo el contenido se pueda decodificar antes de tocar el servidor.
    match &entry.value {
        Value::Hash { fields } => fields.iter().try_for_each(|(f, v)| f.to_vec().and(v.to_vec()).map(|_| ()))?,
        Value::List { items } => items.iter().try_for_each(|i| i.to_vec().map(|_| ()))?,
        Value::Set { members } => members.iter().try_for_each(|m| m.to_vec().map(|_| ()))?,
        Value::Zset { members } => members.iter().try_for_each(|(m, _)| m.to_vec().map(|_| ()))?,
        Value::Stream { entries } => {
            for item in entries {
                if item.id.is_empty() || !item.id.chars().all(|c| c.is_ascii_digit() || c == '-') {
                    return Err(format!("el id de entrada «{}» no es válido", item.id));
                }
                if item.fields.is_empty() {
                    return Err(format!("la entrada {} no tiene campos", item.id));
                }
                item.fields.iter().try_for_each(|(f, v)| f.to_vec().and(v.to_vec()).map(|_| ()))?;
            }
        }
        Value::String { .. } => {}
    }
    Ok(())
}

/// Las órdenes que crean la clave desde cero (sin borrar nada antes ni poner la caducidad). Función pura.
pub fn plan(entry: &Entry) -> Result<Vec<Cmd>, String> {
    check_entry(entry)?;
    let key = entry.key.to_vec()?;
    let mut cmds: Vec<Cmd> = Vec::new();
    match &entry.value {
        Value::String { value } => {
            let mut c = redis::cmd("SET");
            c.arg(key.as_slice()).arg(value.to_vec()?);
            cmds.push(c);
        }
        Value::Hash { fields } => {
            for chunk in fields.chunks(CHUNK) {
                let mut c = redis::cmd("HSET");
                c.arg(key.as_slice());
                for (f, v) in chunk {
                    c.arg(f.to_vec()?).arg(v.to_vec()?);
                }
                cmds.push(c);
            }
        }
        Value::List { items } => {
            for chunk in items.chunks(CHUNK) {
                let mut c = redis::cmd("RPUSH");
                c.arg(key.as_slice());
                for i in chunk {
                    c.arg(i.to_vec()?);
                }
                cmds.push(c);
            }
        }
        Value::Set { members } => {
            for chunk in members.chunks(CHUNK) {
                let mut c = redis::cmd("SADD");
                c.arg(key.as_slice());
                for m in chunk {
                    c.arg(m.to_vec()?);
                }
                cmds.push(c);
            }
        }
        Value::Zset { members } => {
            for chunk in members.chunks(CHUNK) {
                let mut c = redis::cmd("ZADD");
                c.arg(key.as_slice());
                for (m, s) in chunk {
                    // `+inf` / `-inf` los entiende Redis como texto.
                    if s.0.is_finite() {
                        c.arg(s.0);
                    } else if s.0 > 0.0 {
                        c.arg("+inf");
                    } else {
                        c.arg("-inf");
                    }
                    c.arg(m.to_vec()?);
                }
                cmds.push(c);
            }
        }
        Value::Stream { entries } => {
            for item in entries {
                let mut c = redis::cmd("XADD");
                c.arg(key.as_slice()).arg(item.id.as_str());
                for (f, v) in &item.fields {
                    c.arg(f.to_vec()?).arg(v.to_vec()?);
                }
                cmds.push(c);
            }
        }
    }
    Ok(cmds)
}

/// Cuenta lo que se importaría y cuántas claves ya existen. No escribe: sirve en solo lectura.
pub async fn preview(session: &KvSession, db: i64, json: &str) -> Result<ImportPreview, String> {
    let document = parse(json)?;
    let mut out = ImportPreview { keys: document.keys.len(), ..Default::default() };
    let mut by_type: Vec<(String, usize)> = Vec::new();
    let mut valid_keys: Vec<Vec<u8>> = Vec::new();
    for entry in &document.keys {
        match check_entry(entry) {
            Ok(()) => {
                out.valid += 1;
                let name = type_name(&entry.value).to_string();
                match by_type.iter_mut().find(|(n, _)| *n == name) {
                    Some((_, count)) => *count += 1,
                    None => by_type.push((name, 1)),
                }
                valid_keys.push(entry.key.to_vec()?);
            }
            Err(reason) => {
                let shown_key = entry.key.to_vec().map(|k| shown(&k)).unwrap_or_default();
                out.invalid.push(Skipped { key: shown_key, reason });
            }
        }
    }
    by_type.sort();
    out.by_type = by_type;
    for batch in valid_keys.chunks(CHUNK) {
        let mut pipe = redis::pipe();
        for key in batch {
            pipe.cmd("EXISTS").arg(key.as_slice());
        }
        let answers: Vec<u64> = session.run_pipeline(db, &pipe).await?;
        out.existing += answers.iter().filter(|n| **n > 0).count();
    }
    out.invalid.truncate(50);
    Ok(out)
}

/// Texto que hay que escribir en producción para importar.
pub fn confirm_text(valid: usize) -> String {
    format!("importar {valid}")
}

/// Importa. Con la escritura habilitada; en producción, además, hay que escribir `importar N`.
pub async fn import(session: &KvSession, db: i64, json: &str, mode: Mode, confirm: Option<&str>) -> Result<Imported, String> {
    session.require_writable()?;
    let document = parse(json)?;
    let valid: Vec<&Entry> = document.keys.iter().filter(|e| check_entry(e).is_ok()).collect();
    if valid.is_empty() {
        return Err("No hay claves válidas que importar.".to_string());
    }
    if session.production {
        let wanted = confirm_text(valid.len());
        if confirm.map(str::trim) != Some(wanted.as_str()) {
            return Err(format!("En producción hay que escribir «{wanted}» para importar."));
        }
    }
    let (mut imported, mut skipped_existing) = (0usize, 0usize);
    for entry in valid {
        let key = entry.key.to_vec()?;
        if mode == Mode::Skip {
            let exists: u64 = session.run(db, redis::cmd("EXISTS").arg(key.as_slice())).await?;
            if exists > 0 {
                skipped_existing += 1;
                continue;
            }
        }
        // Todo el contenido de la clave sale en una sola transacción: no queda a medias si algo falla.
        let mut pipe = redis::pipe();
        pipe.atomic();
        if mode == Mode::Overwrite {
            pipe.cmd("UNLINK").arg(key.as_slice()).ignore();
        }
        for cmd in plan(entry)? {
            pipe.add_command(cmd).ignore();
        }
        if let Some(ttl) = entry.ttl_ms {
            pipe.cmd("PEXPIRE").arg(key.as_slice()).arg(ttl).ignore();
        }
        let _: () = session.run_pipeline(db, &pipe).await?;
        imported += 1;
    }
    Ok(Imported { imported, skipped_existing })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(cmd: &Cmd) -> Vec<String> {
        cmd.args_iter()
            .map(|a| match a {
                redis::Arg::Simple(bytes) => String::from_utf8_lossy(bytes).into_owned(),
                _ => "<cursor>".to_string(),
            })
            .collect()
    }

    fn text(t: &str) -> Bytes {
        Bytes::Text(t.to_string())
    }

    fn sample() -> Document {
        Document {
            format: FORMAT.into(),
            version: VERSION,
            db: Some(0),
            keys: vec![
                Entry { key: text("s"), ttl_ms: Some(5000), value: Value::String { value: text("hola") } },
                Entry { key: Bytes::Hex { hex: "6bff".into() }, ttl_ms: None, value: Value::Hash { fields: vec![(text("a"), Bytes::Hex { hex: "ff00".into() })] } },
                Entry { key: text("l"), ttl_ms: None, value: Value::List { items: vec![text("1"), text("2")] } },
                Entry { key: text("z"), ttl_ms: None, value: Value::Zset { members: vec![(text("x"), Score(1.5)), (text("y"), Score(f64::INFINITY))] } },
                Entry { key: text("x"), ttl_ms: None, value: Value::Stream { entries: vec![StreamItem { id: "1-0".into(), fields: vec![(text("n"), text("1"))] }] } },
            ],
        }
    }

    #[test]
    fn a_document_round_trips_through_json_including_binary_and_infinite_scores() {
        let json = serde_json::to_string_pretty(&sample()).unwrap();
        assert!(json.contains("\"hex\": \"6bff\"") && json.contains("\"+inf\"") && json.contains("\"ttlMs\": 5000"), "{json}");
        let back = parse(&json).unwrap();
        assert_eq!(back, sample());
        assert_eq!(back.keys[1].key.to_vec().unwrap(), vec![b'k', 0xFF]);
    }

    #[test]
    fn files_that_are_not_exports_are_refused_with_a_clear_message() {
        assert!(parse("no es json").unwrap_err().contains("no es una exportación"));
        assert!(parse(r#"{"format":"otra","version":1,"keys":[]}"#).unwrap_err().contains("no es una exportación de claves"));
        assert!(parse(r#"{"format":"hyrax-redis-export","version":9,"keys":[]}"#).unwrap_err().contains("versión 9"));
        assert!(parse(r#"{"format":"hyrax-redis-export","version":1,"keys":[{"key":"a","type":"raro","value":"x"}]}"#).is_err());
        assert!(parse(r#"{"format":"hyrax-redis-export","version":1,"keys":[]}"#).is_ok());
    }

    #[test]
    fn every_type_becomes_commands_with_data_as_arguments() {
        let doc = sample();
        let a = |i: usize| plan(&doc.keys[i]).unwrap().iter().map(args).collect::<Vec<_>>();
        assert_eq!(a(0), vec![vec!["SET", "s", "hola"]]);
        assert_eq!(a(1).len(), 1);
        assert_eq!(a(2), vec![vec!["RPUSH", "l", "1", "2"]]);
        assert_eq!(a(3), vec![vec!["ZADD", "z", "1.5", "x", "+inf", "y"]]);
        assert_eq!(a(4), vec![vec!["XADD", "x", "1-0", "n", "1"]]);
        // Un valor con comillas o saltos de línea sigue siendo un solo argumento.
        let tricky = Entry { key: text("k"), ttl_ms: None, value: Value::String { value: text("a \"b\"\nSET x y") } };
        assert_eq!(plan(&tricky).unwrap()[0].args_iter().count(), 3);
    }

    #[test]
    fn invalid_entries_are_rejected_before_touching_the_server() {
        let bad = |value: Value, ttl: Option<i64>, key: &str| plan(&Entry { key: text(key), ttl_ms: ttl, value }).unwrap_err();
        assert!(bad(Value::Hash { fields: vec![] }, None, "k").contains("vacía"));
        assert!(bad(Value::String { value: text("x") }, Some(0), "k").contains("caducidad"));
        assert!(bad(Value::String { value: text("x") }, Some(-5), "k").contains("caducidad"));
        assert!(bad(Value::String { value: text("x") }, None, "").contains("vacío"));
        assert!(bad(Value::String { value: Bytes::Hex { hex: "zz".into() } }, None, "k").contains("hexadecimal"));
        assert!(bad(Value::Stream { entries: vec![StreamItem { id: "1;2".into(), fields: vec![(text("a"), text("b"))] }] }, None, "k").contains("id"));
        assert!(bad(Value::Stream { entries: vec![StreamItem { id: "1-0".into(), fields: vec![] }] }, None, "k").contains("campos"));
        assert!(bad(Value::String { value: text("x") }, None, &"k".repeat(MAX_NAME_BYTES + 1)).contains("largo"));
    }

    #[test]
    fn big_collections_are_split_into_chunks() {
        let items: Vec<Bytes> = (0..1200).map(|i| text(&i.to_string())).collect();
        let cmds = plan(&Entry { key: text("l"), ttl_ms: None, value: Value::List { items } }).unwrap();
        assert_eq!(cmds.len(), 3);
        assert_eq!(cmds[0].args_iter().count(), 2 + CHUNK);
        assert_eq!(cmds[2].args_iter().count(), 2 + 200);
    }

    #[test]
    fn production_asks_for_the_count() {
        assert_eq!(confirm_text(12), "importar 12");
    }
}

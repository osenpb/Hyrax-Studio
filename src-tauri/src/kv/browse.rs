//! Explorar Redis en solo lectura: bases, claves (con `SCAN`, nunca `KEYS`) y el valor de cada tipo.
//!
//! Las claves se recorren por páginas para no bloquear el servidor aunque haya millones. El tipo y el TTL de cada
//! página se piden en un solo viaje (tubería). Un valor grande nunca se trae entero: los textos se cortan, y los
//! hashes, conjuntos, listas, conjuntos ordenados y streams se leen por páginas.

use std::collections::HashMap;

use redis::FromRedisValue;
use serde::Serialize;

use super::{KvSession, DEFAULT_DATABASES};

/// Lo máximo que se trae de un texto (el resto se indica como cortado).
pub const MAX_STRING_BYTES: usize = 256 * 1024;
/// Lo máximo que se muestra en hexadecimal de un valor binario.
const MAX_HEX_BYTES: usize = 4 * 1024;
const MAX_PATTERN: usize = 512;
const KINDS: [&str; 6] = ["string", "list", "set", "zset", "hash", "stream"];

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DbInfo {
    pub index: u32,
    pub keys: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyItem {
    pub key: String,
    /// La clave no es texto UTF-8: se muestra con sustituciones y no se puede editar (otra clave se confundiría con ella).
    pub lossy: bool,
    /// Los bytes del nombre en hexadecimal, solo cuando no es UTF-8: con esto sí se puede abrir y editar la clave.
    pub hex: Option<String>,
    pub kind: String,
    /// Milisegundos que le quedan; `None` si no caduca.
    pub ttl_ms: Option<i64>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanPage {
    /// Cursor de la siguiente página ("0" = se terminó). Va como texto: puede pasar de 2^53.
    pub cursor: String,
    pub keys: Vec<KeyItem>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyInfo {
    pub key: String,
    pub hex: Option<String>,
    pub kind: String,
    pub ttl_ms: Option<i64>,
    /// Longitud en la unidad del tipo: bytes, campos, elementos, miembros o entradas.
    pub length: Option<u64>,
    /// Memoria que ocupa (`MEMORY USAGE`), si el usuario puede pedirla.
    pub memory: Option<u64>,
    pub encoding: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pair {
    pub field: String,
    pub value: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Scored {
    pub member: String,
    pub score: f64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamEntry {
    pub id: String,
    pub fields: Vec<Pair>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum KeyValue {
    /// `hyperloglog` es la cardinalidad estimada cuando el texto es en realidad un HyperLogLog (`PFADD`).
    String { text: String, bytes: u64, binary: bool, truncated: bool, hex: Option<String>, hyperloglog: Option<u64> },
    Hash { fields: Vec<Pair>, cursor: String, total: u64 },
    List { items: Vec<String>, start: u64, total: u64 },
    Set { members: Vec<String>, cursor: String, total: u64 },
    Zset { members: Vec<Scored>, start: u64, total: u64 },
    Stream { entries: Vec<StreamEntry>, total: u64, next_before: Option<String> },
    /// RedisJSON: el documento tal como lo devuelve `JSON.GET` y el tipo de su raíz (`object`, `array`…).
    Json { text: String, bytes: u64, truncated: bool, root: String },
    /// RedisTimeSeries: la información de la serie y sus muestras más recientes (la más nueva primero).
    TimeSeries { info: Vec<Pair>, samples: Vec<super::modules::Sample>, total: u64 },
    /// Bloom, Cuckoo, Count-Min, Top-K o t-digest: su información (y los elementos más frecuentes en Top-K).
    Probabilistic { name: String, info: Vec<Pair>, top: Vec<Pair> },
    Other { kind: String },
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn key_text(bytes: Vec<u8>) -> (String, bool) {
    match String::from_utf8(bytes) {
        Ok(text) => (text, false),
        Err(e) => (String::from_utf8_lossy(e.as_bytes()).into_owned(), true),
    }
}

/// `keys=3,expires=1,avg_ttl=0` de cada línea `dbN:` de `INFO keyspace`.
pub fn parse_keyspace(info: &str) -> HashMap<u32, u64> {
    let mut found = HashMap::new();
    for line in info.lines() {
        let Some(rest) = line.trim().strip_prefix("db") else { continue };
        let Some((index, stats)) = rest.split_once(':') else { continue };
        let Ok(index) = index.parse::<u32>() else { continue };
        let keys = stats.split(',').find_map(|part| part.strip_prefix("keys=")).and_then(|n| n.parse::<u64>().ok());
        if let Some(keys) = keys {
            found.insert(index, keys);
        }
    }
    found
}

/// Las bases numeradas con su número de claves (las vacías aparecen con 0).
pub async fn databases(session: &KvSession) -> Result<Vec<DbInfo>, String> {
    let info: String = session.run(session.default_db, redis::cmd("INFO").arg("keyspace")).await?;
    let used = parse_keyspace(&info);
    // `CONFIG GET databases` puede estar prohibido por ACL: entonces se usan las 16 de siempre.
    let count = session
        .run::<Vec<String>>(session.default_db, redis::cmd("CONFIG").arg("GET").arg("databases"))
        .await
        .ok()
        .and_then(|pair| pair.get(1).and_then(|n| n.parse::<u32>().ok()))
        .unwrap_or(DEFAULT_DATABASES);
    let highest = used.keys().copied().max().map_or(0, |m| m + 1);
    Ok((0..count.max(highest).max(1)).map(|index| DbInfo { index, keys: used.get(&index).copied().unwrap_or(0) }).collect())
}

fn check_kind(kind: &str) -> Result<(), String> {
    if KINDS.contains(&kind) {
        Ok(())
    } else {
        Err("Tipo de clave no válido.".to_string())
    }
}

/// Una página de claves. `cursor` empieza en "0"; con `kind` solo se piden claves de ese tipo.
pub async fn scan(
    session: &KvSession,
    db: i64,
    cursor: &str,
    pattern: &str,
    count: u32,
    kind: Option<&str>,
) -> Result<ScanPage, String> {
    let cursor: u64 = cursor.trim().parse().map_err(|_| "El cursor no es válido.".to_string())?;
    let pattern = pattern.trim();
    if pattern.len() > MAX_PATTERN {
        return Err(format!("El patrón es demasiado largo (máximo {MAX_PATTERN} caracteres)."));
    }
    let pattern = if pattern.is_empty() { "*" } else { pattern };
    let mut cmd = redis::cmd("SCAN");
    cmd.arg(cursor).arg("MATCH").arg(pattern).arg("COUNT").arg(count.clamp(10, 1000));
    if let Some(kind) = kind {
        check_kind(kind)?;
        cmd.arg("TYPE").arg(kind);
    }
    let (next, raw): (u64, Vec<Vec<u8>>) = session.run(db, &cmd).await?;

    let mut keys = Vec::with_capacity(raw.len());
    if !raw.is_empty() {
        let mut pipe = redis::pipe();
        for key in &raw {
            pipe.cmd("TYPE").arg(key.as_slice()).cmd("PTTL").arg(key.as_slice());
        }
        let answers: Vec<redis::Value> = session.run_pipeline(db, &pipe).await?;
        for (key, pair) in raw.into_iter().zip(answers.chunks(2)) {
            let kind = pair.first().and_then(|v| String::from_redis_value(v.clone()).ok()).unwrap_or_else(|| "none".to_string());
            let ttl = pair.get(1).and_then(|v| i64::from_redis_value(v.clone()).ok()).unwrap_or(-1);
            if kind == "none" {
                continue; // caducó entre el SCAN y la consulta
            }
            let hex = std::str::from_utf8(&key).is_err().then(|| super::hex_encode(&key));
            let (key, is_lossy) = key_text(key);
            keys.push(KeyItem { key, lossy: is_lossy, hex, kind, ttl_ms: (ttl >= 0).then_some(ttl) });
        }
    }
    Ok(ScanPage { cursor: next.to_string(), keys })
}

/// El comando que da la longitud de un valor de este tipo.
fn length_command(kind: &str) -> Option<&'static str> {
    match kind {
        "string" => Some("STRLEN"),
        "hash" => Some("HLEN"),
        "list" => Some("LLEN"),
        "set" => Some("SCARD"),
        "zset" => Some("ZCARD"),
        "stream" => Some("XLEN"),
        _ => None,
    }
}

async fn kind_of(session: &KvSession, db: i64, key: &[u8]) -> Result<String, String> {
    let kind: String = session.run(db, redis::cmd("TYPE").arg(key)).await?;
    if kind == "none" {
        return Err("La clave ya no existe.".to_string());
    }
    Ok(kind)
}

/// Tipo, TTL, longitud, memoria y codificación de una clave.
pub async fn key_info<K: AsRef<[u8]> + ?Sized>(session: &KvSession, db: i64, key: &K) -> Result<KeyInfo, String> {
    let key: &[u8] = key.as_ref();
    let mut pipe = redis::pipe();
    pipe.cmd("TYPE").arg(key).cmd("PTTL").arg(key);
    let (kind, ttl): (String, i64) = session.run_pipeline(db, &pipe).await?;
    if kind == "none" {
        return Err("La clave ya no existe.".to_string());
    }
    let length = match length_command(&kind) {
        Some(command) => session.run::<u64>(db, redis::cmd(command).arg(key)).await.ok(),
        None => None,
    };
    // Estas dos pueden estar prohibidas por ACL o no existir en el servidor: no deben impedir ver la clave.
    let memory = session.run::<Option<u64>>(db, redis::cmd("MEMORY").arg("USAGE").arg(key)).await.ok().flatten();
    let encoding = session.run::<Option<String>>(db, redis::cmd("OBJECT").arg("ENCODING").arg(key)).await.ok().flatten();
    let hex = std::str::from_utf8(key).is_err().then(|| super::hex_encode(key));
    Ok(KeyInfo { key: String::from_utf8_lossy(key).into_owned(), hex, kind, ttl_ms: (ttl >= 0).then_some(ttl), length, memory, encoding })
}

/// Texto, si lo es, o una vista hexadecimal del principio. Un corte en mitad de un carácter no vuelve binario el valor.
pub fn decode_string(bytes: &[u8], truncated: bool) -> (String, bool, Option<String>) {
    // La vista hexadecimal (el principio, con tope) se da siempre: el visor la ofrece para cualquier texto.
    let shown = &bytes[..bytes.len().min(MAX_HEX_BYTES)];
    let hex = Some(shown.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" "));
    match std::str::from_utf8(bytes) {
        Ok(text) => (text.to_string(), false, hex),
        Err(e) if truncated && e.error_len().is_none() => {
            // Solo se partió el último carácter: se muestra lo entero.
            (String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned(), false, hex)
        }
        Err(_) => (String::new(), true, hex),
    }
}

/// Los HyperLogLog de Redis empiezan por «HYLL», un byte de codificación (0 densa, 1 dispersa) y tres de relleno a cero.
pub fn is_hyperloglog(bytes: &[u8]) -> bool {
    bytes.len() >= 16 && bytes.starts_with(b"HYLL") && bytes[4] <= 1 && bytes[5..8] == [0, 0, 0]
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GeoPoint {
    pub lon: f64,
    pub lat: f64,
}

const MAX_GEO_MEMBERS: usize = 500;

/// Coordenadas de los miembros de un conjunto ordenado que sea de geolocalización (`GEOPOS`, solo lectura).
/// Un miembro que no tiene coordenadas válidas devuelve `None`.
pub async fn geo_positions<K: AsRef<[u8]> + ?Sized>(
    session: &KvSession,
    db: i64,
    key: &K,
    members: &[String],
) -> Result<Vec<Option<GeoPoint>>, String> {
    if members.is_empty() || members.len() > MAX_GEO_MEMBERS {
        return Err(format!("Indica entre 1 y {MAX_GEO_MEMBERS} miembros."));
    }
    let mut cmd = redis::cmd("GEOPOS");
    cmd.arg(key.as_ref());
    for member in members {
        cmd.arg(member.as_str());
    }
    let raw: Vec<Option<(f64, f64)>> = session.run(db, &cmd).await?;
    Ok(raw.into_iter().map(|p| p.map(|(lon, lat)| GeoPoint { lon, lat })).collect())
}

fn pairs(flat: Vec<Vec<u8>>) -> Vec<Pair> {
    flat.chunks(2).filter(|c| c.len() == 2).map(|c| Pair { field: lossy(&c[0]), value: lossy(&c[1]) }).collect()
}

/// El valor de una clave. `position` es el cursor ("0" al empezar, para hashes y conjuntos), el índice de inicio (listas y
/// conjuntos ordenados) o el último id ya visto (streams, hacia atrás); `count` el tamaño de la página.
pub async fn value<K: AsRef<[u8]> + ?Sized>(
    session: &KvSession,
    db: i64,
    key: &K,
    position: &str,
    count: u32,
) -> Result<KeyValue, String> {
    let key: &[u8] = key.as_ref();
    let count = u64::from(count.clamp(1, 1000));
    let kind = kind_of(session, db, key).await?;
    let total = match length_command(&kind) {
        Some(command) => session.run::<u64>(db, redis::cmd(command).arg(key)).await?,
        None => 0,
    };
    let start = || position.trim().parse::<u64>().map_err(|_| "La posición no es válida.".to_string());
    Ok(match kind.as_str() {
        "string" => {
            let bytes: Vec<u8> = session
                .run(db, redis::cmd("GETRANGE").arg(key).arg(0).arg(MAX_STRING_BYTES as i64 - 1))
                .await?;
            let truncated = total as usize > MAX_STRING_BYTES;
            let (text, binary, hex) = decode_string(&bytes, truncated);
            // Un HyperLogLog es un texto con la cabecera «HYLL»: se lee su estimación (nunca con un valor corrupto).
            let hyperloglog = if is_hyperloglog(&bytes) {
                session.run::<u64>(db, redis::cmd("PFCOUNT").arg(key)).await.ok()
            } else {
                None
            };
            KeyValue::String { text, bytes: total, binary, truncated, hex, hyperloglog }
        }
        "hash" => {
            let cursor = start()?;
            let (next, flat): (u64, Vec<Vec<u8>>) =
                session.run(db, redis::cmd("HSCAN").arg(key).arg(cursor).arg("COUNT").arg(count)).await?;
            KeyValue::Hash { fields: pairs(flat), cursor: next.to_string(), total }
        }
        "set" => {
            let cursor = start()?;
            let (next, members): (u64, Vec<Vec<u8>>) =
                session.run(db, redis::cmd("SSCAN").arg(key).arg(cursor).arg("COUNT").arg(count)).await?;
            KeyValue::Set { members: members.iter().map(|m| lossy(m)).collect(), cursor: next.to_string(), total }
        }
        "list" => {
            let first = start()?;
            let items: Vec<Vec<u8>> =
                session.run(db, redis::cmd("LRANGE").arg(key).arg(first).arg(first + count - 1)).await?;
            KeyValue::List { items: items.iter().map(|m| lossy(m)).collect(), start: first, total }
        }
        "zset" => {
            let first = start()?;
            let members: Vec<(Vec<u8>, f64)> = session
                .run(db, redis::cmd("ZRANGE").arg(key).arg(first).arg(first + count - 1).arg("WITHSCORES"))
                .await?;
            KeyValue::Zset {
                members: members.into_iter().map(|(m, score)| Scored { member: lossy(&m), score }).collect(),
                start: first,
                total,
            }
        }
        "stream" => {
            // Las más recientes primero; `position` es el último id que ya se mostró ("0" = desde el final).
            let end = match position.trim() {
                "" | "0" => "+".to_string(),
                id if id.chars().all(|c| c.is_ascii_digit() || c == '-') => format!("({id}"),
                _ => return Err("El id del stream no es válido.".to_string()),
            };
            let raw: Vec<(String, Vec<Vec<u8>>)> = session
                .run(db, redis::cmd("XREVRANGE").arg(key).arg(end).arg("-").arg("COUNT").arg(count))
                .await?;
            let next_before = (raw.len() as u64 == count).then(|| raw.last().map(|(id, _)| id.clone())).flatten();
            KeyValue::Stream {
                entries: raw.into_iter().map(|(id, fields)| StreamEntry { id, fields: pairs(fields) }).collect(),
                total,
                next_before,
            }
        }
        other => super::modules::read(session, db, key, other).await?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keyspace_lists_only_databases_with_keys() {
        let info = "# Keyspace\r\ndb0:keys=12,expires=3,avg_ttl=500\r\ndb3:keys=1,expires=0,avg_ttl=0\r\nnada\r\ndbx:keys=5\r\n";
        let found = parse_keyspace(info);
        assert_eq!(found.get(&0), Some(&12));
        assert_eq!(found.get(&3), Some(&1));
        assert_eq!(found.len(), 2);
        assert!(parse_keyspace("# Keyspace\r\n").is_empty());
    }

    #[test]
    fn text_values_are_shown_and_binary_ones_as_hex() {
        let (text, binary, hex) = decode_string("ñ".as_bytes(), false);
        assert_eq!((text.as_str(), binary, hex.as_deref()), ("ñ", false, Some("C3 B1")), "un texto también trae su vista hexadecimal");
        let (text, binary, hex) = decode_string(&[0xDE, 0xAD, 0xBE, 0xEF], false);
        assert!(text.is_empty() && binary);
        assert_eq!(hex.as_deref(), Some("DE AD BE EF"));
        // Un corte en mitad de «ñ» (2 bytes) no vuelve binario un texto que sí lo es.
        let cut = &"abñ".as_bytes()[..3];
        let (text, binary, _) = decode_string(cut, true);
        assert_eq!((text.as_str(), binary), ("ab", false));
        // Sin corte, el mismo prefijo sí es inválido.
        assert!(decode_string(cut, false).1);
        // El hexadecimal no pasa del límite.
        let big = vec![0xFFu8; 10_000];
        assert_eq!(decode_string(&big, false).2.unwrap().split(' ').count(), MAX_HEX_BYTES);
    }

    #[test]
    fn keys_that_are_not_utf8_are_marked() {
        assert_eq!(key_text(b"user:1".to_vec()), ("user:1".to_string(), false));
        let (shown, is_lossy) = key_text(vec![b'k', 0xFF, b'x']);
        assert!(is_lossy && shown.contains('k') && shown.contains('x'));
    }

    #[test]
    fn hash_replies_are_paired_and_a_trailing_odd_item_is_ignored() {
        let flat = vec![b"a".to_vec(), b"1".to_vec(), b"b".to_vec(), b"2".to_vec(), b"huerfano".to_vec()];
        let p = pairs(flat);
        assert_eq!(p.len(), 2);
        assert_eq!((p[1].field.as_str(), p[1].value.as_str()), ("b", "2"));
    }

    #[test]
    fn a_hyperloglog_is_recognised_only_by_its_exact_header() {
        let mut hll = b"HYLL".to_vec();
        hll.extend([1, 0, 0, 0]);
        hll.extend([0u8; 8]);
        assert!(is_hyperloglog(&hll));
        hll[4] = 0;
        assert!(is_hyperloglog(&hll));
        hll[4] = 2;
        assert!(!is_hyperloglog(&hll), "una codificación desconocida no es un HyperLogLog");
        assert!(!is_hyperloglog(b"HYLL texto normal que empieza igual"));
        assert!(!is_hyperloglog(b"HYLL"), "demasiado corto");
        assert!(!is_hyperloglog(b"hola mundo, esto es texto"));
    }

    #[test]
    fn only_known_types_are_accepted_as_a_filter() {
        for kind in KINDS {
            assert!(check_kind(kind).is_ok());
        }
        assert!(check_kind("json").is_err());
        assert!(check_kind("").is_err());
        assert_eq!(length_command("zset"), Some("ZCARD"));
        assert_eq!(length_command("ReJSON-RL"), None);
    }

    #[test]
    fn values_serialise_with_a_type_tag_the_interface_can_switch_on() {
        let json = serde_json::to_value(KeyValue::Hash {
            fields: vec![Pair { field: "a".into(), value: "1".into() }],
            cursor: "0".into(),
            total: 1,
        })
        .unwrap();
        assert_eq!(json["type"], "hash");
        assert_eq!(json["fields"][0]["field"], "a");
        let json = serde_json::to_value(KeyValue::Stream { entries: vec![], total: 0, next_before: Some("1-1".into()) }).unwrap();
        assert_eq!(json["type"], "stream");
        assert_eq!(json["nextBefore"], "1-1");
    }
}

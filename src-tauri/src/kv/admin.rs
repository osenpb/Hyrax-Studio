//! Panel del servidor de Redis: resumen de `INFO`, clientes conectados, `SLOWLOG` y análisis de claves grandes.
//!
//! Todo es lectura salvo cerrar un cliente (`CLIENT KILL ID`), que exige la escritura habilitada. Nada de esto usa
//! `KEYS`, y el análisis de claves es un **muestreo** acotado (nunca recorre una base enorme entera).

use std::collections::HashMap;

use redis::Value;
use serde::Serialize;

use super::reply::{int, text};
use super::KvSession;

/// Líneas de `SLOWLOG` y de `CLIENT LIST` que se devuelven como máximo.
const MAX_SLOWLOG: usize = 128;
const MAX_CLIENTS: usize = 500;
/// Cada argumento de una orden lenta se corta a esto: puede llevar valores grandes o secretos.
const MAX_ARG_CHARS: usize = 200;
/// El análisis de claves mira como mucho esto y hace como mucho tantos viajes de `SCAN`.
pub const MAX_SAMPLE: usize = 5000;
const MAX_SCAN_CALLS: usize = 400;
const TOP: usize = 20;

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ServerSummary {
    pub version: String,
    pub mode: String,
    pub os: String,
    pub role: String,
    pub uptime_seconds: u64,
    pub connected_clients: u64,
    pub blocked_clients: u64,
    pub used_memory: u64,
    pub used_memory_peak: u64,
    /// 0 = sin tope.
    pub max_memory: u64,
    pub max_memory_policy: String,
    pub ops_per_sec: u64,
    pub total_commands: u64,
    pub keyspace_hits: u64,
    pub keyspace_misses: u64,
    /// Porcentaje de aciertos (0 a 100); `None` si todavía no hubo lecturas.
    pub hit_rate: Option<f64>,
    pub evicted_keys: u64,
    pub expired_keys: u64,
    pub connected_replicas: u64,
    pub persistence: String,
    /// Claves por base (solo las que tienen).
    pub databases: Vec<(u32, u64)>,
}

/// `campo:valor` de cada línea de `INFO` (ignora los títulos `# Server` y las líneas vacías).
pub fn parse_info(info: &str) -> HashMap<String, String> {
    info.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            line.split_once(':').map(|(k, v)| (k.to_string(), v.to_string()))
        })
        .collect()
}

pub fn summarize(info: &str) -> ServerSummary {
    let f = parse_info(info);
    let text = |name: &str| f.get(name).cloned().unwrap_or_default();
    let num = |name: &str| f.get(name).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let hits = num("keyspace_hits");
    let misses = num("keyspace_misses");
    let name = if f.get("server_name").map(String::as_str) == Some("valkey") { "Valkey" } else { "Redis" };
    let aof = f.get("aof_enabled").map(String::as_str) == Some("1");
    let rdb = f.get("rdb_last_save_time").is_some();
    let persistence = match (rdb, aof) {
        (_, true) => "AOF",
        (true, false) => "RDB",
        _ => "",
    }
    .to_string();
    let mut databases: Vec<(u32, u64)> = super::browse::parse_keyspace(info).into_iter().collect();
    databases.sort_unstable();
    ServerSummary {
        version: format!("{name} {}", text("redis_version")),
        mode: text("redis_mode"),
        os: text("os"),
        role: text("role"),
        uptime_seconds: num("uptime_in_seconds"),
        connected_clients: num("connected_clients"),
        blocked_clients: num("blocked_clients"),
        used_memory: num("used_memory"),
        used_memory_peak: num("used_memory_peak"),
        max_memory: num("maxmemory"),
        max_memory_policy: text("maxmemory_policy"),
        ops_per_sec: num("instantaneous_ops_per_sec"),
        total_commands: num("total_commands_processed"),
        keyspace_hits: hits,
        keyspace_misses: misses,
        hit_rate: (hits + misses > 0).then(|| hits as f64 * 100.0 / (hits + misses) as f64),
        evicted_keys: num("evicted_keys"),
        expired_keys: num("expired_keys"),
        connected_replicas: num("connected_slaves"),
        persistence,
        databases,
    }
}

pub async fn server_summary(session: &KvSession) -> Result<ServerSummary, String> {
    // `INFO` sin sección trae todas las que no cuestan nada (`everything` incluiría comandos y latencias).
    let info: String = session.run(session.default_db, &redis::cmd("INFO")).await?;
    Ok(summarize(&info))
}

// ------------------------------------------------------------------------------------------------
// Clientes
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClientInfo {
    pub id: u64,
    pub addr: String,
    pub name: String,
    pub user: String,
    pub db: i64,
    pub age_seconds: u64,
    pub idle_seconds: u64,
    pub last_command: String,
    pub flags: String,
    /// El cliente es esta aplicación (no se puede cerrar desde aquí).
    pub is_self: bool,
}

/// Líneas de `CLIENT LIST`: `id=3 addr=127.0.0.1:5000 name= age=10 idle=0 db=0 cmd=get ...`.
pub fn parse_clients(list: &str) -> Vec<ClientInfo> {
    list.lines()
        .filter_map(|line| {
            let f: HashMap<&str, &str> = line.split(' ').filter_map(|p| p.split_once('=')).collect();
            let get = |k: &str| f.get(k).copied().unwrap_or("").to_string();
            let num = |k: &str| f.get(k).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            let id = f.get("id")?.parse::<u64>().ok()?;
            Some(ClientInfo {
                id,
                addr: get("addr"),
                name: get("name"),
                user: get("user"),
                db: f.get("db").and_then(|v| v.parse().ok()).unwrap_or(0),
                age_seconds: num("age"),
                idle_seconds: num("idle"),
                last_command: get("cmd"),
                flags: get("flags"),
                is_self: get("lib-name").to_lowercase().starts_with("hyrax"),
            })
        })
        .collect()
}

pub async fn clients(session: &KvSession) -> Result<Vec<ClientInfo>, String> {
    let list: String = session.run(session.default_db, redis::cmd("CLIENT").arg("LIST")).await?;
    let mut all = parse_clients(&list);
    all.truncate(MAX_CLIENTS);
    Ok(all)
}

/// Cierra un cliente por su id. Solo con la escritura habilitada, y nunca esta misma aplicación.
pub async fn kill_client(session: &KvSession, id: u64) -> Result<(), String> {
    crate::dropping::refuse_in_production(session.production)?;
    session.require_writable()?;
    let list: String = session.run(session.default_db, redis::cmd("CLIENT").arg("LIST").arg("ID").arg(id)).await?;
    let found = parse_clients(&list).into_iter().find(|c| c.id == id).ok_or_else(|| "El cliente ya no está conectado.".to_string())?;
    if found.is_self {
        return Err("Ese cliente es Hyrax Studio: no se cierra desde aquí.".to_string());
    }
    let closed: u64 = session.run(session.default_db, redis::cmd("CLIENT").arg("KILL").arg("ID").arg(id)).await?;
    if closed == 0 {
        return Err("El cliente ya no está conectado.".to_string());
    }
    Ok(())
}

// ------------------------------------------------------------------------------------------------
// SLOWLOG
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SlowEntry {
    pub id: i64,
    /// Segundos desde 1970 en que se ejecutó.
    pub at: i64,
    pub micros: i64,
    pub command: String,
    pub client: String,
}

fn shorten(arg: String) -> String {
    if arg.chars().count() <= MAX_ARG_CHARS {
        return arg;
    }
    let cut: String = arg.chars().take(MAX_ARG_CHARS).collect();
    format!("{cut}…")
}

pub fn parse_slowlog(reply: &Value) -> Vec<SlowEntry> {
    let Value::Array(entries) = reply else { return Vec::new() };
    entries
        .iter()
        .filter_map(|entry| {
            let Value::Array(f) = entry else { return None };
            if f.len() < 4 {
                return None;
            }
            let Value::Array(args) = &f[3] else { return None };
            Some(SlowEntry {
                id: int(&f[0]),
                at: int(&f[1]),
                micros: int(&f[2]),
                command: args.iter().map(|a| shorten(text(a).unwrap_or_default())).collect::<Vec<_>>().join(" "),
                client: f.get(4).and_then(text).unwrap_or_default(),
            })
        })
        .collect()
}

pub async fn slowlog(session: &KvSession, count: usize) -> Result<Vec<SlowEntry>, String> {
    let n = count.clamp(1, MAX_SLOWLOG);
    let reply: Value = session.run(session.default_db, redis::cmd("SLOWLOG").arg("GET").arg(n)).await?;
    Ok(parse_slowlog(&reply))
}

// ------------------------------------------------------------------------------------------------
// Análisis de claves (muestreo)
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BigKey {
    pub key: String,
    pub hex: Option<String>,
    pub kind: String,
    pub bytes: u64,
    pub ttl_ms: Option<i64>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct KindStats {
    pub kind: String,
    pub keys: u64,
    pub bytes: u64,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Analysis {
    pub sampled: u64,
    /// Se paró en el tope de la muestra o de viajes: hay más claves que no se miraron.
    pub partial: bool,
    pub without_ttl: u64,
    pub total_bytes: u64,
    pub by_kind: Vec<KindStats>,
    pub biggest: Vec<BigKey>,
}

/// Junta las cifras de una muestra de `(clave, tipo, bytes, ttl_ms)` (función pura, probada sin servidor).
pub fn aggregate(rows: Vec<(Vec<u8>, String, u64, i64)>, partial: bool) -> Analysis {
    let mut by: HashMap<String, KindStats> = HashMap::new();
    let mut without_ttl = 0;
    let mut total = 0;
    for (_, kind, bytes, ttl) in &rows {
        let stats = by.entry(kind.clone()).or_insert_with(|| KindStats { kind: kind.clone(), ..Default::default() });
        stats.keys += 1;
        stats.bytes += bytes;
        total += bytes;
        if *ttl < 0 {
            without_ttl += 1;
        }
    }
    let sampled = rows.len() as u64;
    let mut sorted = rows;
    sorted.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
    let biggest = sorted
        .into_iter()
        .take(TOP)
        .map(|(key, kind, bytes, ttl)| BigKey {
            hex: std::str::from_utf8(&key).is_err().then(|| super::hex_encode(&key)),
            key: String::from_utf8_lossy(&key).into_owned(),
            kind,
            bytes,
            ttl_ms: (ttl >= 0).then_some(ttl),
        })
        .collect();
    let mut by_kind: Vec<KindStats> = by.into_values().collect();
    by_kind.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.kind.cmp(&b.kind)));
    Analysis { sampled, partial, without_ttl, total_bytes: total, by_kind, biggest }
}

/// Mide una muestra de hasta `sample` claves de la base (`SCAN` + `MEMORY USAGE SAMPLES 5`, en tuberías).
pub async fn analyze(session: &KvSession, db: i64, sample: usize) -> Result<Analysis, String> {
    let want = sample.clamp(100, MAX_SAMPLE);
    let mut cursor: u64 = 0;
    let mut rows: Vec<(Vec<u8>, String, u64, i64)> = Vec::new();
    let mut partial = true;
    for _ in 0..MAX_SCAN_CALLS {
        let (next, page): (u64, Vec<Vec<u8>>) =
            session.run(db, redis::cmd("SCAN").arg(cursor).arg("COUNT").arg(500)).await?;
        if !page.is_empty() {
            let mut pipe = redis::pipe();
            for key in &page {
                pipe.cmd("TYPE").arg(key.as_slice()).cmd("MEMORY").arg("USAGE").arg(key.as_slice()).arg("SAMPLES").arg(5).cmd("PTTL").arg(key.as_slice());
            }
            let answers: Vec<Value> = session.run_pipeline(db, &pipe).await?;
            for (key, three) in page.into_iter().zip(answers.chunks(3)) {
                let kind = three.first().and_then(text).unwrap_or_default();
                if kind == "none" || kind.is_empty() {
                    continue; // caducó entre el SCAN y la medición
                }
                let bytes = three.get(1).map(int).filter(|b| *b >= 0).unwrap_or(0) as u64;
                let ttl = three.get(2).map(int).unwrap_or(-1);
                rows.push((key, kind, bytes, ttl));
            }
        }
        cursor = next;
        if cursor == 0 {
            partial = false;
            break;
        }
        if rows.len() >= want {
            break;
        }
    }
    if rows.len() > want {
        rows.truncate(want);
        partial = true;
    }
    Ok(aggregate(rows, partial))
}

#[cfg(test)]
mod tests {
    use super::*;

    const INFO: &str = "# Server\r\nredis_version:7.2.4\r\nredis_mode:standalone\r\nos:Linux 6.1 x86_64\r\nuptime_in_seconds:3600\r\n\
        # Clients\r\nconnected_clients:3\r\nblocked_clients:1\r\n# Memory\r\nused_memory:1048576\r\nused_memory_peak:2097152\r\nmaxmemory:0\r\n\
        maxmemory_policy:noeviction\r\n# Stats\r\ntotal_commands_processed:500\r\ninstantaneous_ops_per_sec:12\r\nkeyspace_hits:90\r\nkeyspace_misses:10\r\n\
        expired_keys:4\r\nevicted_keys:0\r\n# Replication\r\nrole:master\r\nconnected_slaves:2\r\n# Persistence\r\nrdb_last_save_time:1700000000\r\naof_enabled:0\r\n\
        # Keyspace\r\ndb3:keys=1,expires=0,avg_ttl=0\r\ndb0:keys=12,expires=3,avg_ttl=500\r\n";

    #[test]
    fn the_summary_reads_the_fields_that_matter_and_computes_the_hit_rate() {
        let s = summarize(INFO);
        assert_eq!(s.version, "Redis 7.2.4");
        assert_eq!((s.mode.as_str(), s.role.as_str(), s.persistence.as_str()), ("standalone", "master", "RDB"));
        assert_eq!((s.uptime_seconds, s.connected_clients, s.blocked_clients, s.connected_replicas), (3600, 3, 1, 2));
        assert_eq!((s.used_memory, s.used_memory_peak, s.max_memory), (1_048_576, 2_097_152, 0));
        assert_eq!((s.ops_per_sec, s.total_commands, s.expired_keys), (12, 500, 4));
        assert_eq!(s.hit_rate, Some(90.0));
        assert_eq!(s.databases, vec![(0, 12), (3, 1)]);
        // Sin lecturas todavía no hay porcentaje, y un texto vacío no rompe nada.
        assert_eq!(summarize("keyspace_hits:0\r\nkeyspace_misses:0").hit_rate, None);
        assert_eq!(summarize("").version, "Redis ");
    }

    #[test]
    fn clients_are_listed_and_this_app_is_recognised() {
        let list = "id=3 addr=127.0.0.1:5000 laddr=127.0.0.1:6379 name= age=10 idle=2 flags=N db=0 cmd=get user=default lib-name=hyrax-studio\n\
            id=4 addr=10.0.0.5:9000 name=worker age=100 idle=50 flags=N db=2 cmd=brpop user=app lib-name=redis-py\n\
            basura\n";
        // Redis no admite espacios en lib-name: la aplicación se anuncia como «hyrax-studio».
        let clients = parse_clients(list);
        assert_eq!(clients.len(), 2);
        assert!(clients[0].is_self && !clients[1].is_self);
        assert_eq!((clients[1].id, clients[1].db, clients[1].name.as_str(), clients[1].last_command.as_str()), (4, 2, "worker", "brpop"));
        assert_eq!((clients[0].age_seconds, clients[0].idle_seconds), (10, 2));
    }

    #[test]
    fn the_slowlog_is_read_and_long_arguments_are_cut() {
        let long = "x".repeat(500);
        let reply = Value::Array(vec![
            Value::Array(vec![
                Value::Int(7),
                Value::Int(1_700_000_000),
                Value::Int(15_000),
                Value::Array(vec![Value::BulkString(b"SET".to_vec()), Value::BulkString(b"k".to_vec()), Value::BulkString(long.into_bytes())]),
                Value::BulkString(b"127.0.0.1:5000".to_vec()),
                Value::BulkString(b"".to_vec()),
            ]),
            Value::Array(vec![Value::Int(1)]), // incompleta: se ignora
        ]);
        let entries = parse_slowlog(&reply);
        assert_eq!(entries.len(), 1);
        assert_eq!((entries[0].id, entries[0].micros, entries[0].client.as_str()), (7, 15_000, "127.0.0.1:5000"));
        assert!(entries[0].command.starts_with("SET k xxx") && entries[0].command.ends_with('…'));
        assert!(entries[0].command.chars().count() < 215);
        assert!(parse_slowlog(&Value::Nil).is_empty());
    }

    #[test]
    fn the_analysis_ranks_by_size_counts_keys_without_expiry_and_groups_by_type() {
        let rows = vec![
            (b"a".to_vec(), "string".to_string(), 100, -1),
            (b"b".to_vec(), "hash".to_string(), 5000, 60_000),
            (b"c".to_vec(), "string".to_string(), 300, -1),
            (vec![b'd', 0xFF], "list".to_string(), 5000, -1),
        ];
        let a = aggregate(rows, true);
        assert_eq!((a.sampled, a.partial, a.without_ttl, a.total_bytes), (4, true, 3, 10_400));
        // Empatadas en tamaño, por nombre; la clave no UTF-8 trae sus bytes.
        assert_eq!(a.biggest.iter().map(|k| k.bytes).collect::<Vec<_>>(), vec![5000, 5000, 300, 100]);
        assert_eq!(a.biggest[0].key, "b");
        assert_eq!(a.biggest[0].ttl_ms, Some(60_000));
        assert_eq!(a.biggest[1].hex.as_deref(), Some("64ff"));
        assert_eq!(a.by_kind[0], KindStats { kind: "hash".into(), keys: 1, bytes: 5000 });
        assert_eq!(a.by_kind.iter().find(|k| k.kind == "string").unwrap().keys, 2);
        assert_eq!(aggregate(vec![], false).biggest.len(), 0);
    }
}

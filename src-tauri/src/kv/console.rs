//! Consola de comandos de Redis con tres clases de órdenes:
//!
//! * **Lectura** (lista cerrada): salen siempre.
//! * **Bloqueadas**: nunca salen desde la consola, ni con la escritura habilitada (borran todo, cambian la configuración
//!   del servidor, ejecutan código, bloquean la conexión o cambian su estado).
//! * **Escritura**: todo lo demás (también las órdenes de módulos que no conocemos): solo con la escritura habilitada.
//!
//! La lista es un guardarraíl de la aplicación: Redis no tiene solo lectura por sesión. La barrera real es un usuario
//! ACL con `+@read`.

use std::time::Instant;

use redis::Value;
use serde::Serialize;

use super::KvSession;

/// Lo máximo que se devuelve de una respuesta (texto) y de elementos de una lista.
const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
const MAX_ITEMS: usize = 5000;
const MAX_ARGS: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Read,
    Write,
    Blocked(&'static str),
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsoleOutput {
    pub text: String,
    pub is_error: bool,
    pub elapsed_ms: u64,
}

/// Órdenes que no se admiten nunca: la razón es lo que se le explica a la persona.
const BLOCKED: &[(&str, &str)] = &[
    ("FLUSHALL", "borra todas las bases"),
    ("FLUSHDB", "borra toda la base"),
    ("SHUTDOWN", "apaga el servidor"),
    ("DEBUG", "es una orden de depuración del servidor"),
    ("CONFIG", "cambia o lee la configuración del servidor"),
    ("KEYS", "recorre todo el espacio de claves y bloquea el servidor; usa SCAN"),
    ("SAVE", "bloquea el servidor mientras escribe en disco"),
    ("BGSAVE", "escribe en el disco del servidor"),
    ("BGREWRITEAOF", "escribe en el disco del servidor"),
    ("SLAVEOF", "cambia la replicación"),
    ("REPLICAOF", "cambia la replicación"),
    ("FAILOVER", "cambia la replicación"),
    ("EVAL", "ejecuta código en el servidor"),
    ("EVALSHA", "ejecuta código en el servidor"),
    ("EVAL_RO", "ejecuta código en el servidor"),
    ("EVALSHA_RO", "ejecuta código en el servidor"),
    ("FCALL", "ejecuta código en el servidor"),
    ("FCALL_RO", "ejecuta código en el servidor"),
    ("FUNCTION", "gestiona código del servidor"),
    ("SCRIPT", "gestiona código del servidor"),
    ("MODULE", "carga código nativo en el servidor"),
    ("ACL", "cambia los usuarios del servidor"),
    ("CLUSTER", "administra el clúster"),
    ("MIGRATE", "mueve claves a otro servidor"),
    ("MONITOR", "deja la conexión en un modo continuo"),
    ("CLIENT", "cambia o cierra conexiones"),
    ("SELECT", "cambia la base de la conexión: elige la base en el árbol"),
    ("MOVE", "mueve la clave a otra base"),
    ("COPY", "puede escribir en otra base"),
    ("SWAPDB", "intercambia dos bases"),
    ("MULTI", "las transacciones no se pueden mantener entre órdenes de la consola"),
    ("EXEC", "las transacciones no se pueden mantener entre órdenes de la consola"),
    ("DISCARD", "las transacciones no se pueden mantener entre órdenes de la consola"),
    ("WATCH", "las transacciones no se pueden mantener entre órdenes de la consola"),
    ("UNWATCH", "las transacciones no se pueden mantener entre órdenes de la consola"),
    ("AUTH", "la sesión ya está autenticada"),
    ("HELLO", "cambia el protocolo de la conexión"),
    ("RESET", "reinicia la conexión"),
    ("QUIT", "cierra la conexión"),
    ("SUBSCRIBE", "deja la conexión esperando mensajes"),
    ("PSUBSCRIBE", "deja la conexión esperando mensajes"),
    ("SSUBSCRIBE", "deja la conexión esperando mensajes"),
    ("UNSUBSCRIBE", "deja la conexión esperando mensajes"),
    ("PUNSUBSCRIBE", "deja la conexión esperando mensajes"),
    ("BLPOP", "bloquea la conexión esperando datos"),
    ("BRPOP", "bloquea la conexión esperando datos"),
    ("BLMOVE", "bloquea la conexión esperando datos"),
    ("BLMPOP", "bloquea la conexión esperando datos"),
    ("BRPOPLPUSH", "bloquea la conexión esperando datos"),
    ("BZPOPMIN", "bloquea la conexión esperando datos"),
    ("BZPOPMAX", "bloquea la conexión esperando datos"),
    ("BZMPOP", "bloquea la conexión esperando datos"),
    ("WAIT", "bloquea la conexión esperando réplicas"),
    ("WAITAOF", "bloquea la conexión esperando réplicas"),
    ("SYNC", "inicia una replicación"),
    ("PSYNC", "inicia una replicación"),
    ("LATENCY", "es una orden de diagnóstico del servidor"),
    ("SLOWLOG", "es una orden de diagnóstico del servidor"),
];

/// Órdenes de solo lectura que se permiten sin habilitar la escritura.
const READ: &[&str] = &[
    "GET", "MGET", "GETRANGE", "SUBSTR", "STRLEN", "LCS", "EXISTS", "TYPE", "TTL", "PTTL", "EXPIRETIME", "PEXPIRETIME",
    "DBSIZE", "SCAN", "SSCAN", "HSCAN", "ZSCAN", "HGET", "HMGET", "HGETALL", "HKEYS", "HVALS", "HLEN", "HEXISTS",
    "HSTRLEN", "HRANDFIELD", "LLEN", "LRANGE", "LINDEX", "LPOS", "SCARD", "SMEMBERS", "SISMEMBER", "SMISMEMBER",
    "SRANDMEMBER", "SINTER", "SUNION", "SDIFF", "SINTERCARD", "ZCARD", "ZRANGE", "ZRANGEBYSCORE", "ZRANGEBYLEX",
    "ZREVRANGE", "ZREVRANGEBYSCORE", "ZREVRANGEBYLEX", "ZSCORE", "ZMSCORE", "ZRANK", "ZREVRANK", "ZCOUNT", "ZLEXCOUNT",
    "ZRANDMEMBER", "ZUNION", "ZINTER", "ZDIFF", "ZINTERCARD", "XLEN", "XRANGE", "XREVRANGE", "XPENDING", "GETBIT",
    "BITCOUNT", "BITPOS", "PFCOUNT", "GEOPOS", "GEODIST", "GEOHASH", "GEOSEARCH", "GEORADIUS_RO",
    // Módulos de Redis Stack (solo lectura).
    "JSON.GET", "JSON.MGET", "JSON.TYPE", "JSON.STRLEN", "JSON.ARRLEN", "JSON.OBJLEN", "JSON.OBJKEYS", "JSON.RESP",
    "TS.GET", "TS.RANGE", "TS.REVRANGE", "TS.MGET", "TS.INFO", "TS.QUERYINDEX",
    "BF.EXISTS", "BF.MEXISTS", "BF.INFO", "BF.CARD", "CF.EXISTS", "CF.MEXISTS", "CF.COUNT", "CF.INFO",
    "CMS.QUERY", "CMS.INFO", "TOPK.QUERY", "TOPK.COUNT", "TOPK.LIST", "TOPK.INFO",
    "TDIGEST.CDF", "TDIGEST.QUANTILE", "TDIGEST.MIN", "TDIGEST.MAX", "TDIGEST.INFO", "TDIGEST.RANK", "TDIGEST.REVRANK",
    "FT.SEARCH", "FT.INFO", "FT._LIST", "FT.EXPLAIN", "FT.TAGVALS", "FT.SPELLCHECK",
    "GEORADIUSBYMEMBER_RO", "SORT_RO", "INFO", "TIME", "PING", "ECHO", "LASTSAVE", "RANDOMKEY",
];

/// Subórdenes de lectura de las órdenes que tienen varias.
const READ_SUB: &[(&str, &[&str])] = &[
    ("OBJECT", &["ENCODING", "FREQ", "IDLETIME", "REFCOUNT", "HELP"]),
    ("MEMORY", &["USAGE"]),
    ("XINFO", &["STREAM", "GROUPS", "CONSUMERS", "HELP"]),
    ("COMMAND", &["COUNT", "DOCS", "INFO", "LIST", "GETKEYS"]),
    ("PUBSUB", &["CHANNELS", "NUMSUB", "NUMPAT", "SHARDCHANNELS", "SHARDNUMSUB"]),
];

fn upper(arg: &[u8]) -> String {
    String::from_utf8_lossy(arg).to_uppercase()
}

/// A qué clase pertenece una orden ya partida en argumentos (el primero es el nombre).
pub fn classify(args: &[Vec<u8>]) -> Class {
    let Some(first) = args.first() else { return Class::Blocked("la orden está vacía") };
    let name = upper(first);
    if let Some((_, why)) = BLOCKED.iter().find(|(n, _)| *n == name) {
        return Class::Blocked(why);
    }
    // XREAD con BLOCK espera datos y deja la conexión parada.
    if name == "XREAD" || name == "XREADGROUP" {
        if args.iter().any(|a| upper(a) == "BLOCK") {
            return Class::Blocked("BLOCK deja la conexión esperando datos");
        }
        return if name == "XREAD" { Class::Read } else { Class::Write };
    }
    if let Some((_, subs)) = READ_SUB.iter().find(|(n, _)| *n == name) {
        return match args.get(1).map(|a| upper(a)) {
            Some(sub) if subs.contains(&sub.as_str()) => Class::Read,
            _ => Class::Write,
        };
    }
    if READ.contains(&name.as_str()) {
        Class::Read
    } else {
        Class::Write
    }
}

/// Parte una línea como lo hace `redis-cli`: espacios, comillas dobles con escapes (`\n`, `\xNN`…) y simples.
pub fn tokenize(line: &str) -> Result<Vec<Vec<u8>>, String> {
    let bytes = line.as_bytes();
    let mut args = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let mut current = Vec::new();
        match bytes[i] {
            quote @ (b'"' | b'\'') => {
                i += 1;
                let mut closed = false;
                while i < bytes.len() {
                    let c = bytes[i];
                    if c == quote {
                        closed = true;
                        i += 1;
                        break;
                    }
                    if c == b'\\' && i + 1 < bytes.len() {
                        let next = bytes[i + 1];
                        if quote == b'"' {
                            match next {
                                b'n' => current.push(b'\n'),
                                b'r' => current.push(b'\r'),
                                b't' => current.push(b'\t'),
                                b'b' => current.push(8),
                                b'a' => current.push(7),
                                b'x' => {
                                    let hex = line.get(i + 2..i + 4).and_then(|h| u8::from_str_radix(h, 16).ok());
                                    match hex {
                                        Some(value) => {
                                            current.push(value);
                                            i += 4;
                                            continue;
                                        }
                                        None => current.push(b'x'),
                                    }
                                }
                                other => current.push(other),
                            }
                            i += 2;
                            continue;
                        } else if next == b'\'' {
                            current.push(b'\'');
                            i += 2;
                            continue;
                        }
                    }
                    current.push(c);
                    i += 1;
                }
                if !closed {
                    return Err("Hay unas comillas sin cerrar.".to_string());
                }
                if i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    return Err("Después de unas comillas tiene que haber un espacio.".to_string());
                }
            }
            _ => {
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    current.push(bytes[i]);
                    i += 1;
                }
            }
        }
        args.push(current);
        if args.len() > MAX_ARGS {
            return Err(format!("Demasiados argumentos (máximo {MAX_ARGS})."));
        }
    }
    if args.is_empty() {
        return Err("Escribe una orden.".to_string());
    }
    Ok(args)
}

fn quoted(bytes: &[u8]) -> String {
    let mut out = String::from("\"");
    match std::str::from_utf8(bytes) {
        Ok(text) => {
            for c in text.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c if (c as u32) < 0x20 => out.push_str(&format!("\\x{:02x}", c as u32)),
                    c => out.push(c),
                }
            }
        }
        Err(_) => bytes.iter().for_each(|b| out.push_str(&format!("\\x{b:02x}"))),
    }
    out.push('"');
    out
}

/// Escribe una respuesta como lo hace `redis-cli`: `(integer) 3`, `"texto"`, listas numeradas y con sangría.
pub fn format_value(value: &Value) -> String {
    let mut out = String::new();
    write_value(value, 0, &mut out);
    if out.len() > MAX_OUTPUT_BYTES {
        let mut cut = MAX_OUTPUT_BYTES;
        while !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
        out.push_str("\n… (la respuesta se cortó)");
    }
    out
}

fn write_value(value: &Value, depth: usize, out: &mut String) {
    let pad = " ".repeat(depth * 3);
    let list = |items: &mut dyn Iterator<Item = (String, &Value)>, total: usize, out: &mut String| {
        if total == 0 {
            out.push_str("(empty)");
            return;
        }
        let width = total.min(MAX_ITEMS).to_string().len();
        for (n, (label, item)) in items.take(MAX_ITEMS).enumerate() {
            if n > 0 {
                out.push('\n');
                out.push_str(&pad);
            }
            out.push_str(&format!("{:>width$}) ", label));
            write_value(item, depth + 1, out);
        }
        if total > MAX_ITEMS {
            out.push('\n');
            out.push_str(&pad);
            out.push_str(&format!("… ({} más)", total - MAX_ITEMS));
        }
    };
    match value {
        Value::Nil => out.push_str("(nil)"),
        Value::Int(n) => out.push_str(&format!("(integer) {n}")),
        Value::BulkString(bytes) => out.push_str(&quoted(bytes)),
        Value::SimpleString(text) => out.push_str(text),
        Value::Okay => out.push_str("OK"),
        Value::Double(d) => out.push_str(&format!("(double) {d}")),
        Value::Boolean(b) => out.push_str(if *b { "(true)" } else { "(false)" }),
        Value::BigNumber(n) => out.push_str(&format!("(big number) {}", String::from_utf8_lossy(n))),
        Value::VerbatimString { text, .. } => out.push_str(&quoted(text.as_bytes())),
        Value::Array(items) | Value::Set(items) => {
            list(&mut items.iter().enumerate().map(|(i, v)| ((i + 1).to_string(), v)), items.len(), out)
        }
        Value::Map(pairs) => {
            if pairs.is_empty() {
                out.push_str("(empty)");
                return;
            }
            for (n, (key, val)) in pairs.iter().take(MAX_ITEMS).enumerate() {
                if n > 0 {
                    out.push('\n');
                    out.push_str(&pad);
                }
                out.push_str(&format!("{}# ", n + 1));
                write_value(key, depth + 1, out);
                out.push_str(" => ");
                write_value(val, depth + 1, out);
            }
        }
        Value::ServerError(e) => out.push_str(&format!("(error) {e:?}")),
        other => out.push_str(&format!("{other:?}")),
    }
}

/// Ejecuta una línea de la consola. La clase de la orden decide si sale: el motivo del rechazo siempre se explica.
pub async fn run(session: &KvSession, db: i64, line: &str) -> Result<ConsoleOutput, String> {
    let args = tokenize(line)?;
    let name = String::from_utf8_lossy(&args[0]).to_string();
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '|' | ':')) {
        return Err("El nombre de la orden no es válido.".to_string());
    }
    match classify(&args) {
        Class::Blocked(why) => {
            return Err(format!("{} no se puede ejecutar desde la consola: {why}.", name.to_uppercase()));
        }
        Class::Write => {
            if !session.writable() {
                return Err(format!(
                    "{} no es una orden de lectura: la sesión está en modo solo lectura. Habilita la escritura para ejecutarla.",
                    name.to_uppercase()
                ));
            }
        }
        Class::Read => {}
    }
    let mut cmd = redis::cmd(&name);
    for arg in &args[1..] {
        cmd.arg(arg.as_slice());
    }
    let started = Instant::now();
    let reply: Result<Value, String> = session.run(db, &cmd).await;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(match reply {
        Ok(value) => ConsoleOutput { text: format_value(&value), is_error: false, elapsed_ms },
        // Un error del servidor es parte normal de la conversación (como en redis-cli): se muestra, no se lanza.
        Err(message) if message.starts_with("Error de Redis") || message.contains("ACL") => {
            ConsoleOutput { text: format!("(error) {message}"), is_error: true, elapsed_ms }
        }
        Err(message) => return Err(message),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<Vec<u8>> {
        tokenize(line).unwrap()
    }

    fn class(line: &str) -> Class {
        classify(&args(line))
    }

    #[test]
    fn the_line_is_split_like_redis_cli() {
        assert_eq!(args("GET user:1"), [b"GET".to_vec(), b"user:1".to_vec()]);
        assert_eq!(args("  SET   k   v  "), [b"SET".to_vec(), b"k".to_vec(), b"v".to_vec()]);
        assert_eq!(args(r#"SET k "hola mundo""#)[2], b"hola mundo");
        assert_eq!(args(r#"SET k "a\nb\t\"c\"""#)[2], b"a\nb\t\"c\"");
        assert_eq!(args(r#"SET k "\xde\xad""#)[2], vec![0xDE, 0xAD]);
        assert_eq!(args("SET k 'it\\'s'")[2], b"it's");
        assert_eq!(args(r#"SET k 'sin \n escapes'"#)[2], br"sin \n escapes");
        assert_eq!(args(r#"SET "" v"#)[1], b"");
        assert!(tokenize("SET k \"abierta").unwrap_err().contains("sin cerrar"));
        assert!(tokenize("SET k \"a\"b").unwrap_err().contains("espacio"));
        assert!(tokenize("   ").unwrap_err().contains("Escribe"));
        let many = "A ".repeat(MAX_ARGS + 2);
        assert!(tokenize(&many).unwrap_err().contains("Demasiados"));
    }

    #[test]
    fn reads_are_allowed_writes_need_the_window_and_dangerous_ones_never_run() {
        for line in ["get k", "HGETALL h", "scan 0 match a* count 10", "TTL k", "INFO keyspace", "object encoding k", "memory usage k", "xinfo stream s", "XREAD COUNT 2 STREAMS s 0"] {
            assert_eq!(class(line), Class::Read, "{line}");
        }
        for line in ["SET k v", "del k", "HSET h f v", "EXPIRE k 10", "RENAME a b", "SORT l STORE d", "XADD s * a 1", "UNLINK k", "COMMAND FLUSH", "OBJECT FOO", "MEMORY PURGE", "ALGUNA.ORDEN.DE.MODULO x", "XREADGROUP GROUP g c STREAMS s >"] {
            assert_eq!(class(line), Class::Write, "{line}");
        }
        for line in [
            "FLUSHALL", "flushdb", "FLUSHALL ASYNC", "CONFIG SET dir /tmp", "CONFIG GET *", "KEYS *", "DEBUG SLEEP 5", "SHUTDOWN NOSAVE", "EVAL \"return 1\" 0",
            "FCALL f 0", "FUNCTION LOAD x", "SCRIPT FLUSH", "MODULE LOAD x", "ACL SETUSER x", "CLIENT KILL ID 1", "SELECT 3", "MOVE k 2", "COPY a b DB 3",
            "MULTI", "EXEC", "WATCH k", "SUBSCRIBE c", "BLPOP l 0", "XREAD BLOCK 0 STREAMS s $", "REPLICAOF host 6379", "MONITOR", "SAVE", "AUTH x", "HELLO 3",
        ] {
            assert!(matches!(class(line), Class::Blocked(_)), "{line}");
        }
        assert!(matches!(classify(&[]), Class::Blocked(_)));
        // La detección no depende de mayúsculas, ni de dónde está el espacio de nombres.
        assert!(matches!(class("fLuShAlL"), Class::Blocked(_)));
    }

    #[test]
    fn replies_are_written_like_redis_cli() {
        let f = |v: Value| format_value(&v);
        assert_eq!(f(Value::Nil), "(nil)");
        assert_eq!(f(Value::Int(3)), "(integer) 3");
        assert_eq!(f(Value::Okay), "OK");
        assert_eq!(f(Value::SimpleString("PONG".into())), "PONG");
        assert_eq!(f(Value::BulkString(b"a\"b\n".to_vec())), "\"a\\\"b\\n\"");
        assert_eq!(f(Value::BulkString(vec![0xFF, 0x01])), "\"\\xff\\x01\"");
        assert_eq!(f(Value::Array(vec![])), "(empty)");
        assert_eq!(f(Value::Array(vec![Value::BulkString(b"a".to_vec()), Value::Int(2)])), "1) \"a\"\n2) (integer) 2");
        let nested = Value::Array(vec![Value::Array(vec![Value::Int(1), Value::Int(2)]), Value::Nil]);
        assert_eq!(f(nested), "1) 1) (integer) 1\n   2) (integer) 2\n2) (nil)");
        assert_eq!(f(Value::Map(vec![(Value::BulkString(b"k".to_vec()), Value::Int(1))])), "1# \"k\" => (integer) 1");
        assert_eq!(f(Value::Boolean(true)), "(true)");
    }

    #[test]
    fn a_huge_reply_is_cut_and_says_so() {
        let items: Vec<Value> = (0..MAX_ITEMS as i64 + 10).map(Value::Int).collect();
        let text = format_value(&Value::Array(items));
        assert!(text.contains("10 más"), "{}", &text[text.len().saturating_sub(80)..]);
        let big = Value::BulkString(vec![b'x'; MAX_OUTPUT_BYTES + 100]);
        let text = format_value(&big);
        assert!(text.len() < MAX_OUTPUT_BYTES + 100 && text.ends_with("(la respuesta se cortó)"));
    }

    #[tokio::test]
    async fn blocked_and_write_commands_are_refused_before_reaching_the_server() {
        let p: crate::models::ConnectionProfile = serde_json::from_str(
            r#"{"id":"r","name":"r","host":"127.0.0.1","port":1,"database":"","user":"","engine":"redis"}"#,
        )
        .unwrap();
        let session = super::super::session(&p).unwrap();
        // El puerto 1 no tiene servidor: estos rechazos ocurren antes de intentar conectar.
        let blocked = run(&session, 0, "FLUSHALL").await.unwrap_err();
        assert!(blocked.contains("FLUSHALL no se puede ejecutar"), "{blocked}");
        session.set_writable(true);
        let still = run(&session, 0, "KEYS *").await.unwrap_err();
        assert!(still.contains("usa SCAN"), "{still}");
        session.set_writable(false);
        let write = run(&session, 0, "SET k v").await.unwrap_err();
        assert!(write.contains("solo lectura"), "{write}");
        assert!(run(&session, 0, "").await.unwrap_err().contains("Escribe"));
        assert!(run(&session, 0, "G;ET k").await.unwrap_err().contains("no es válido"));
    }

    #[test]
    fn module_reads_are_reads_and_module_writes_are_writes() {
        let class = |line: &str| classify(&tokenize(line).unwrap());
        for read in ["JSON.GET doc $.name", "ts.range temp - +", "BF.EXISTS seen a", "TOPK.LIST tk WITHCOUNT", "FT.SEARCH idx hola", "FT._LIST", "TDIGEST.QUANTILE td 0.5"] {
            assert_eq!(class(read), Class::Read, "{read}");
        }
        for write in ["JSON.SET doc $ {}", "JSON.DEL doc", "TS.ADD temp * 1", "TS.CREATE temp", "BF.ADD seen a", "FT.CREATE idx ON HASH SCHEMA t TEXT", "FT.DROPINDEX idx", "FT.ALTER idx SCHEMA ADD x TEXT"] {
            assert_eq!(class(write), Class::Write, "{write}");
        }
    }
}

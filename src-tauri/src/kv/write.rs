//! Cambios en Redis. Solo salen con la escritura habilitada (ventana de 10 minutos; en producción, con confirmación
//! escrita: eso lo exige el comando que la habilita, no este módulo).
//!
//! Todas las operaciones pasan por `apply`, que arma la orden con `plan` (una función pura, probada sin servidor) y
//! nunca construye órdenes pegando texto: cada dato viaja como argumento.

use redis::Cmd;
use serde::{Deserialize, Serialize};

use super::KvSession;

/// Lo más grande que se escribe de una vez (el valor, un campo o un miembro).
pub const MAX_VALUE_BYTES: usize = 1024 * 1024;
const MAX_KEY_BYTES: usize = 4096;
const MAX_STREAM_FIELDS: usize = 200;

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Mutation {
    /// Crea o reemplaza un texto. Con `keep_ttl` conserva la caducidad que ya tenía.
    SetString { value: String, keep_ttl: bool },
    Delete,
    /// Caducidad en segundos; `None` la quita.
    SetTtl { seconds: Option<u64> },
    HashSet { field: String, value: String },
    HashDelete { field: String },
    ListPush { value: String, front: bool },
    ListSet { index: u64, value: String },
    /// Quita la primera aparición del valor.
    ListRemove { value: String },
    SetAdd { member: String },
    SetRemove { member: String },
    ZsetAdd { member: String, score: f64 },
    ZsetRemove { member: String },
    StreamAdd { fields: Vec<(String, String)> },
    StreamDelete { id: String },
    /// Crea o reemplaza un texto a partir de bytes en hexadecimal (valores que no son texto).
    SetBytes { hex: String, keep_ttl: bool },
    /// Cambia el nombre de la clave; sin `overwrite` falla si el nuevo ya existe.
    Rename { to: String, overwrite: bool },
    /// Copia la clave (con su caducidad) con otro nombre; sin `overwrite` falla si el nuevo ya existe.
    Copy { to: String, overwrite: bool },
    /// Crea una clave nueva con un primer elemento: falla si la clave ya existe. `name` es el campo (hash y stream) o el
    /// miembro (conjunto ordenado); `value` es el valor, o la puntuación en un conjunto ordenado.
    Create { kind: String, name: Option<String>, value: String, seconds: Option<u64> },
    /// Crea un grupo de consumidores; `id` es `$` (solo lo nuevo), `0` (todo) o un id concreto. La clave debe existir.
    StreamGroupCreate { group: String, id: String },
    StreamGroupDestroy { group: String },
    /// Mueve el punto de lectura del grupo.
    StreamGroupSetId { group: String, id: String },
    StreamConsumerDelete { group: String, consumer: String },
    /// Confirma entradas pendientes (`XACK`).
    StreamAck { group: String, ids: Vec<String> },
    /// Reemplaza un documento RedisJSON entero (la clave debe ser de ese tipo). El JSON se valida antes de enviarlo.
    JsonSet { json: String },
    /// Añade una muestra a una serie de RedisTimeSeries; sin marca de tiempo usa la hora del servidor.
    TsAdd { timestamp: Option<i64>, value: f64 },
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ApplyResult {
    /// Cuántos elementos se tocaron (0 = no había nada que cambiar).
    pub affected: u64,
    /// El id de la entrada nueva, en `StreamAdd`.
    pub id: Option<String>,
}

fn check_key(key: &[u8]) -> Result<(), String> {
    if key.is_empty() {
        return Err("Falta el nombre de la clave.".to_string());
    }
    if key.len() > MAX_KEY_BYTES {
        return Err(format!("El nombre de la clave es demasiado largo (máximo {MAX_KEY_BYTES} bytes)."));
    }
    Ok(())
}

fn check_value(value: &str) -> Result<(), String> {
    if value.len() > MAX_VALUE_BYTES {
        return Err(format!("El valor es demasiado grande (máximo {} KB).", MAX_VALUE_BYTES / 1024));
    }
    Ok(())
}

fn check_seconds(seconds: u64) -> Result<(), String> {
    if seconds == 0 {
        return Err("Una caducidad de 0 segundos borraría la clave: usa Eliminar.".to_string());
    }
    if seconds > 10 * 365 * 24 * 3600 {
        return Err("La caducidad es demasiado larga.".to_string());
    }
    Ok(())
}

fn check_group(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 256 {
        return Err("El nombre del grupo debe tener entre 1 y 256 caracteres.".to_string());
    }
    Ok(())
}

/// `$`, `0`, `1700000000000-0`… (con `$` solo vale al crear o mover un grupo).
fn check_group_id(id: &str) -> Result<(), String> {
    if id == "$" {
        return Ok(());
    }
    check_id(id)
}

fn check_id(id: &str) -> Result<(), String> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit() || c == '-') {
        return Err("El id de la entrada no es válido.".to_string());
    }
    Ok(())
}

/// La orden que hace el cambio. No habla con el servidor.
pub fn plan<K: AsRef<[u8]> + ?Sized>(key: &K, mutation: &Mutation) -> Result<Cmd, String> {
    let key: &[u8] = key.as_ref();
    check_key(key)?;
    let mut cmd;
    match mutation {
        Mutation::SetBytes { hex, keep_ttl } => {
            let bytes = super::hex_decode(hex)?;
            if bytes.len() > MAX_VALUE_BYTES {
                return Err(format!("El valor es demasiado grande (máximo {} KB).", MAX_VALUE_BYTES / 1024));
            }
            cmd = redis::cmd("SET");
            cmd.arg(key).arg(bytes.as_slice());
            if *keep_ttl {
                cmd.arg("KEEPTTL");
            }
        }
        Mutation::Rename { to, overwrite } | Mutation::Copy { to, overwrite } => {
            check_key(to.as_bytes())?;
            if to.as_bytes() == key {
                return Err("El nombre nuevo es igual al actual.".to_string());
            }
            let is_copy = matches!(mutation, Mutation::Copy { .. });
            cmd = redis::cmd(match (is_copy, overwrite) {
                (true, _) => "COPY",
                (false, true) => "RENAME",
                (false, false) => "RENAMENX",
            });
            cmd.arg(key).arg(to);
            if is_copy && *overwrite {
                cmd.arg("REPLACE");
            }
        }
        Mutation::Create { kind, name, value, seconds } => {
            check_value(value)?;
            if let Some(name) = name {
                check_value(name)?;
            }
            if let Some(seconds) = seconds {
                check_seconds(*seconds)?;
            }
            let named = || name.as_deref().filter(|n| !n.is_empty()).ok_or_else(|| "Falta el nombre del campo o del miembro.".to_string());
            match kind.as_str() {
                "string" => {
                    cmd = redis::cmd("SET");
                    cmd.arg(key).arg(value).arg("NX");
                }
                "hash" => {
                    cmd = redis::cmd("HSET");
                    cmd.arg(key).arg(named()?).arg(value);
                }
                "list" => {
                    cmd = redis::cmd("RPUSH");
                    cmd.arg(key).arg(value);
                }
                "set" => {
                    cmd = redis::cmd("SADD");
                    cmd.arg(key).arg(value);
                }
                "zset" => {
                    let score: f64 = value.trim().parse().map_err(|_| "La puntuación debe ser un número.".to_string())?;
                    if !score.is_finite() {
                        return Err("La puntuación debe ser un número finito.".to_string());
                    }
                    cmd = redis::cmd("ZADD");
                    cmd.arg(key).arg(score).arg(named()?);
                }
                "stream" => {
                    cmd = redis::cmd("XADD");
                    cmd.arg(key).arg("*").arg(named()?).arg(value);
                }
                _ => return Err("Tipo de clave no válido.".to_string()),
            }
        }
        Mutation::SetString { value, keep_ttl } => {
            check_value(value)?;
            cmd = redis::cmd("SET");
            cmd.arg(key).arg(value);
            if *keep_ttl {
                cmd.arg("KEEPTTL");
            }
        }
        // UNLINK libera la memoria en segundo plano: una clave enorme no detiene el servidor.
        Mutation::Delete => {
            cmd = redis::cmd("UNLINK");
            cmd.arg(key);
        }
        Mutation::SetTtl { seconds: Some(0) } => {
            return Err("Una caducidad de 0 segundos borraría la clave: usa Eliminar.".to_string());
        }
        Mutation::SetTtl { seconds: Some(seconds) } => {
            check_seconds(*seconds)?;
            cmd = redis::cmd("EXPIRE");
            cmd.arg(key).arg(*seconds);
        }
        Mutation::SetTtl { seconds: None } => {
            cmd = redis::cmd("PERSIST");
            cmd.arg(key);
        }
        Mutation::HashSet { field, value } => {
            check_value(field)?;
            check_value(value)?;
            cmd = redis::cmd("HSET");
            cmd.arg(key).arg(field).arg(value);
        }
        Mutation::HashDelete { field } => {
            cmd = redis::cmd("HDEL");
            cmd.arg(key).arg(field);
        }
        Mutation::ListPush { value, front } => {
            check_value(value)?;
            cmd = redis::cmd(if *front { "LPUSH" } else { "RPUSH" });
            cmd.arg(key).arg(value);
        }
        Mutation::ListSet { index, value } => {
            check_value(value)?;
            cmd = redis::cmd("LSET");
            cmd.arg(key).arg(*index).arg(value);
        }
        Mutation::ListRemove { value } => {
            cmd = redis::cmd("LREM");
            cmd.arg(key).arg(1).arg(value);
        }
        Mutation::SetAdd { member } => {
            check_value(member)?;
            cmd = redis::cmd("SADD");
            cmd.arg(key).arg(member);
        }
        Mutation::SetRemove { member } => {
            cmd = redis::cmd("SREM");
            cmd.arg(key).arg(member);
        }
        Mutation::ZsetAdd { member, score } => {
            check_value(member)?;
            if !score.is_finite() {
                return Err("La puntuación debe ser un número finito.".to_string());
            }
            cmd = redis::cmd("ZADD");
            cmd.arg(key).arg(*score).arg(member);
        }
        Mutation::ZsetRemove { member } => {
            cmd = redis::cmd("ZREM");
            cmd.arg(key).arg(member);
        }
        Mutation::StreamAdd { fields } => {
            if fields.is_empty() {
                return Err("Una entrada necesita al menos un campo.".to_string());
            }
            if fields.len() > MAX_STREAM_FIELDS {
                return Err(format!("Demasiados campos (máximo {MAX_STREAM_FIELDS})."));
            }
            cmd = redis::cmd("XADD");
            cmd.arg(key).arg("*");
            for (field, value) in fields {
                check_value(field)?;
                check_value(value)?;
                cmd.arg(field).arg(value);
            }
        }
        Mutation::StreamDelete { id } => {
            check_id(id)?;
            cmd = redis::cmd("XDEL");
            cmd.arg(key).arg(id);
        }
        Mutation::StreamGroupCreate { group, id } => {
            check_group(group)?;
            check_group_id(id)?;
            cmd = redis::cmd("XGROUP");
            cmd.arg("CREATE").arg(key).arg(group).arg(id);
        }
        Mutation::StreamGroupDestroy { group } => {
            check_group(group)?;
            cmd = redis::cmd("XGROUP");
            cmd.arg("DESTROY").arg(key).arg(group);
        }
        Mutation::StreamGroupSetId { group, id } => {
            check_group(group)?;
            check_group_id(id)?;
            cmd = redis::cmd("XGROUP");
            cmd.arg("SETID").arg(key).arg(group).arg(id);
        }
        Mutation::StreamConsumerDelete { group, consumer } => {
            check_group(group)?;
            check_group(consumer)?;
            cmd = redis::cmd("XGROUP");
            cmd.arg("DELCONSUMER").arg(key).arg(group).arg(consumer);
        }
        Mutation::JsonSet { json } => {
            check_value(json)?;
            serde_json::from_str::<serde_json::Value>(json).map_err(|e| format!("El JSON no es válido: {e}"))?;
            cmd = redis::cmd("JSON.SET");
            cmd.arg(key).arg("$").arg(json);
        }
        Mutation::TsAdd { timestamp, value } => {
            if !value.is_finite() {
                return Err("El valor debe ser un número finito.".to_string());
            }
            if timestamp.is_some_and(|t| t < 0) {
                return Err("La marca de tiempo no puede ser negativa.".to_string());
            }
            cmd = redis::cmd("TS.ADD");
            cmd.arg(key);
            match timestamp {
                Some(t) => cmd.arg(*t),
                None => cmd.arg("*"),
            };
            cmd.arg(*value);
        }
        Mutation::StreamAck { group, ids } => {
            check_group(group)?;
            if ids.is_empty() || ids.len() > MAX_STREAM_FIELDS {
                return Err(format!("Indica entre 1 y {MAX_STREAM_FIELDS} ids para confirmar."));
            }
            cmd = redis::cmd("XACK");
            cmd.arg(key).arg(group);
            for id in ids {
                check_id(id)?;
                cmd.arg(id);
            }
        }
    }
    Ok(cmd)
}

/// Aplica un cambio. Falla sin tocar nada si la sesión está en solo lectura.
pub async fn apply<K: AsRef<[u8]> + ?Sized>(
    session: &KvSession,
    db: i64,
    key: &K,
    mutation: &Mutation,
) -> Result<ApplyResult, String> {
    let key: &[u8] = key.as_ref();
    session.require_writable()?;
    let cmd = plan(key, mutation)?;
    if let Mutation::Create { seconds, .. } = mutation {
        // Una clave nueva no pisa una que ya existe, sea del tipo que sea.
        if session.run::<u64>(db, redis::cmd("EXISTS").arg(key)).await? > 0 {
            return Err("La clave ya existe: elige otro nombre.".to_string());
        }
        // El primer elemento y la caducidad salen juntos: no queda una clave sin caducidad si lo segundo falla.
        let mut pipe = redis::pipe();
        pipe.atomic().add_command(cmd);
        if let Some(seconds) = seconds {
            pipe.cmd("EXPIRE").arg(key).arg(*seconds);
        }
        let _: redis::Value = session.run_pipeline(db, &pipe).await?;
        return Ok(ApplyResult { affected: 1, id: None });
    }
    if let Mutation::Rename { to, .. } | Mutation::Copy { to, .. } = mutation {
        let reply: redis::Value = session.run(db, &cmd).await?;
        // RENAMENX y COPY contestan 0 cuando el nombre nuevo ya existe; RENAME contesta OK.
        if matches!(reply, redis::Value::Int(0)) {
            return Err("Ya existe una clave con ese nombre.".to_string());
        }
        return Ok(ApplyResult { affected: 1, id: Some(to.clone()) });
    }
    // Estas dos solo valen sobre una clave que ya es de ese tipo de módulo (no crean ni reemplazan otra cosa).
    if let Mutation::JsonSet { .. } | Mutation::TsAdd { .. } = mutation {
        let wanted = if matches!(mutation, Mutation::JsonSet { .. }) { "ReJSON-RL" } else { "TSDB-TYPE" };
        let kind: String = session.run(db, redis::cmd("TYPE").arg(key)).await?;
        if kind != wanted {
            return Err(format!("La clave no es de tipo {wanted} (es {kind})."));
        }
    }
    if let Mutation::SetString { .. } | Mutation::SetBytes { .. } = mutation {
        // `SET` reemplaza la clave sea del tipo que sea: no se deja pisar un hash o una lista sin querer.
        let kind: String = session.run(db, redis::cmd("TYPE").arg(key)).await?;
        if kind != "none" && kind != "string" {
            return Err(format!("La clave ya existe y es de tipo {kind}: elimínala antes de crearla como texto."));
        }
    }
    Ok(match mutation {
        Mutation::StreamAdd { .. } => {
            let id: String = session.run(db, &cmd).await?;
            ApplyResult { affected: 1, id: Some(id) }
        }
        Mutation::SetString { .. } | Mutation::SetBytes { .. } => {
            let _: String = session.run(db, &cmd).await?;
            ApplyResult { affected: 1, id: None }
        }
        Mutation::ListSet { .. } | Mutation::StreamGroupCreate { .. } | Mutation::StreamGroupSetId { .. } | Mutation::JsonSet { .. } => {
            let _: String = session.run(db, &cmd).await?;
            ApplyResult { affected: 1, id: None }
        }
        Mutation::TsAdd { .. } => {
            let ts: i64 = session.run(db, &cmd).await?;
            ApplyResult { affected: 1, id: Some(ts.to_string()) }
        }
        Mutation::SetTtl { .. } => {
            let changed: u64 = session.run(db, &cmd).await?;
            if changed == 0 {
                return Err("La clave ya no existe o no tenía caducidad.".to_string());
            }
            ApplyResult { affected: changed, id: None }
        }
        // `LPUSH`/`RPUSH` devuelven la longitud nueva, no cuántos se tocaron.
        Mutation::ListPush { .. } => {
            let _: u64 = session.run(db, &cmd).await?;
            ApplyResult { affected: 1, id: None }
        }
        _ => ApplyResult { affected: session.run::<u64>(db, &cmd).await?, id: None },
    })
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

    fn name_and_args(cmd: &Cmd) -> Vec<String> {
        args(cmd)
    }

    #[test]
    fn every_operation_builds_its_command_with_data_as_arguments() {
        let set = plan("k", &Mutation::SetString { value: "v".into(), keep_ttl: true }).unwrap();
        assert_eq!(name_and_args(&set), ["SET", "k", "v", "KEEPTTL"]);
        let set = plan("k", &Mutation::SetString { value: "v".into(), keep_ttl: false }).unwrap();
        assert_eq!(name_and_args(&set), ["SET", "k", "v"]);
        assert_eq!(name_and_args(&plan("k", &Mutation::Delete).unwrap()), ["UNLINK", "k"]);
        assert_eq!(name_and_args(&plan("k", &Mutation::SetTtl { seconds: Some(60) }).unwrap()), ["EXPIRE", "k", "60"]);
        assert_eq!(name_and_args(&plan("k", &Mutation::SetTtl { seconds: None }).unwrap()), ["PERSIST", "k"]);
        assert_eq!(
            name_and_args(&plan("h", &Mutation::HashSet { field: "f".into(), value: "x".into() }).unwrap()),
            ["HSET", "h", "f", "x"]
        );
        assert_eq!(name_and_args(&plan("h", &Mutation::HashDelete { field: "f".into() }).unwrap()), ["HDEL", "h", "f"]);
        assert_eq!(name_and_args(&plan("l", &Mutation::ListPush { value: "a".into(), front: true }).unwrap()), ["LPUSH", "l", "a"]);
        assert_eq!(name_and_args(&plan("l", &Mutation::ListPush { value: "a".into(), front: false }).unwrap()), ["RPUSH", "l", "a"]);
        assert_eq!(name_and_args(&plan("l", &Mutation::ListSet { index: 2, value: "z".into() }).unwrap()), ["LSET", "l", "2", "z"]);
        assert_eq!(name_and_args(&plan("l", &Mutation::ListRemove { value: "z".into() }).unwrap()), ["LREM", "l", "1", "z"]);
        assert_eq!(name_and_args(&plan("s", &Mutation::SetAdd { member: "m".into() }).unwrap()), ["SADD", "s", "m"]);
        assert_eq!(name_and_args(&plan("s", &Mutation::SetRemove { member: "m".into() }).unwrap()), ["SREM", "s", "m"]);
        assert_eq!(name_and_args(&plan("z", &Mutation::ZsetAdd { member: "m".into(), score: 1.5 }).unwrap()), ["ZADD", "z", "1.5", "m"]);
        assert_eq!(name_and_args(&plan("z", &Mutation::ZsetRemove { member: "m".into() }).unwrap()), ["ZREM", "z", "m"]);
        let add = plan("x", &Mutation::StreamAdd { fields: vec![("a".into(), "1".into()), ("b".into(), "2".into())] }).unwrap();
        assert_eq!(name_and_args(&add), ["XADD", "x", "*", "a", "1", "b", "2"]);
        assert_eq!(name_and_args(&plan("x", &Mutation::StreamDelete { id: "1-0".into() }).unwrap()), ["XDEL", "x", "1-0"]);
    }

    #[test]
    fn create_rename_copy_and_bytes_build_their_commands() {
        let create = |kind: &str, name: Option<&str>, value: &str| Mutation::Create {
            kind: kind.into(),
            name: name.map(str::to_string),
            value: value.into(),
            seconds: None,
        };
        assert_eq!(name_and_args(&plan("k", &create("string", None, "v")).unwrap()), ["SET", "k", "v", "NX"]);
        assert_eq!(name_and_args(&plan("k", &create("hash", Some("f"), "v")).unwrap()), ["HSET", "k", "f", "v"]);
        assert_eq!(name_and_args(&plan("k", &create("list", None, "v")).unwrap()), ["RPUSH", "k", "v"]);
        assert_eq!(name_and_args(&plan("k", &create("set", None, "v")).unwrap()), ["SADD", "k", "v"]);
        assert_eq!(name_and_args(&plan("k", &create("zset", Some("m"), " 2.5 ")).unwrap()), ["ZADD", "k", "2.5", "m"]);
        assert_eq!(name_and_args(&plan("k", &create("stream", Some("f"), "v")).unwrap()), ["XADD", "k", "*", "f", "v"]);

        assert_eq!(name_and_args(&plan("a", &Mutation::Rename { to: "b".into(), overwrite: false }).unwrap()), ["RENAMENX", "a", "b"]);
        assert_eq!(name_and_args(&plan("a", &Mutation::Rename { to: "b".into(), overwrite: true }).unwrap()), ["RENAME", "a", "b"]);
        assert_eq!(name_and_args(&plan("a", &Mutation::Copy { to: "b".into(), overwrite: false }).unwrap()), ["COPY", "a", "b"]);
        assert_eq!(name_and_args(&plan("a", &Mutation::Copy { to: "b".into(), overwrite: true }).unwrap()), ["COPY", "a", "b", "REPLACE"]);

        // Bytes: el hexadecimal se decodifica y viaja como un solo argumento binario.
        let set = plan("k", &Mutation::SetBytes { hex: "DE AD be ef".into(), keep_ttl: true }).unwrap();
        let sent: Vec<Vec<u8>> = set.args_iter().map(|a| match a { redis::Arg::Simple(b) => b.to_vec(), _ => vec![] }).collect();
        assert_eq!(sent, [b"SET".to_vec(), b"k".to_vec(), vec![0xDE, 0xAD, 0xBE, 0xEF], b"KEEPTTL".to_vec()]);

        // Una clave con bytes que no son UTF-8 también se construye.
        let binary_key: &[u8] = &[b'k', 0xFF];
        assert!(plan(binary_key, &Mutation::Delete).is_ok());
    }

    #[test]
    fn consumer_group_operations_build_their_commands_and_reject_bad_input() {
        let a = |m: &Mutation| args(&plan("s", m).unwrap());
        assert_eq!(a(&Mutation::StreamGroupCreate { group: "g".into(), id: "$".into() }), ["XGROUP", "CREATE", "s", "g", "$"]);
        assert_eq!(a(&Mutation::StreamGroupSetId { group: "g".into(), id: "5-0".into() }), ["XGROUP", "SETID", "s", "g", "5-0"]);
        assert_eq!(a(&Mutation::StreamGroupDestroy { group: "g".into() }), ["XGROUP", "DESTROY", "s", "g"]);
        assert_eq!(a(&Mutation::StreamConsumerDelete { group: "g".into(), consumer: "c".into() }), ["XGROUP", "DELCONSUMER", "s", "g", "c"]);
        assert_eq!(a(&Mutation::StreamAck { group: "g".into(), ids: vec!["1-0".into(), "2-0".into()] }), ["XACK", "s", "g", "1-0", "2-0"]);
        for bad in [
            Mutation::StreamGroupCreate { group: String::new(), id: "0".into() },
            Mutation::StreamGroupCreate { group: "g".into(), id: "$; FLUSHALL".into() },
            Mutation::StreamGroupSetId { group: "g".into(), id: "".into() },
            Mutation::StreamAck { group: "g".into(), ids: vec![] },
            Mutation::StreamAck { group: "g".into(), ids: vec!["1-0".into(), "$".into()] },
            Mutation::StreamConsumerDelete { group: "g".into(), consumer: String::new() },
        ] {
            assert!(plan("s", &bad).is_err(), "{bad:?}");
        }
        let json: Mutation = serde_json::from_str(r#"{"op":"streamAck","group":"g","ids":["1-0"]}"#).unwrap();
        assert!(matches!(json, Mutation::StreamAck { .. }));
    }

    #[test]
    fn the_new_operations_reject_bad_input_before_any_command_is_built() {
        let create = |kind: &str, name: Option<&str>, value: &str, seconds: Option<u64>| Mutation::Create {
            kind: kind.into(),
            name: name.map(str::to_string),
            value: value.into(),
            seconds,
        };
        assert!(plan("a", &Mutation::Rename { to: "a".into(), overwrite: false }).unwrap_err().contains("igual"));
        assert!(plan("a", &Mutation::Copy { to: "".into(), overwrite: false }).unwrap_err().contains("Falta"));
        assert!(plan("a", &Mutation::SetBytes { hex: "abc".into(), keep_ttl: false }).unwrap_err().contains("par"));
        assert!(plan("a", &Mutation::SetBytes { hex: "zz".into(), keep_ttl: false }).unwrap_err().contains("hexadecimal"));
        let too_big = "00".repeat(MAX_VALUE_BYTES + 1);
        assert!(plan("a", &Mutation::SetBytes { hex: too_big, keep_ttl: false }).unwrap_err().contains("demasiado grande"));
        assert!(plan("k", &create("hash", None, "v", None)).unwrap_err().contains("nombre del campo"));
        assert!(plan("k", &create("hash", Some(""), "v", None)).unwrap_err().contains("nombre del campo"));
        assert!(plan("k", &create("zset", Some("m"), "abc", None)).unwrap_err().contains("número"));
        assert!(plan("k", &create("zset", Some("m"), "inf", None)).unwrap_err().contains("finito"));
        assert!(plan("k", &create("json", None, "v", None)).unwrap_err().contains("Tipo"));
        assert!(plan("k", &create("string", None, "v", Some(0))).unwrap_err().contains("Eliminar"));
        assert!(plan("k", &create("string", None, "v", Some(u64::MAX))).unwrap_err().contains("larga"));
        assert!(plan("", &create("string", None, "v", None)).unwrap_err().contains("Falta"));
    }

    #[test]
    fn a_value_with_quotes_or_newlines_stays_one_argument() {
        // No hay forma de que un valor se convierta en otra orden: viaja entero como argumento.
        let nasty = "a\"b'c\r\nFLUSHALL\r\n".to_string();
        let cmd = plan("k", &Mutation::SetString { value: nasty.clone(), keep_ttl: false }).unwrap();
        let all = args(&cmd);
        assert_eq!(all.len(), 3);
        assert_eq!(all[2], nasty);
    }

    #[test]
    fn invalid_input_is_rejected_before_any_command_is_built() {
        let too_big = "x".repeat(MAX_VALUE_BYTES + 1);
        assert!(plan("k", &Mutation::SetString { value: too_big.clone(), keep_ttl: false }).unwrap_err().contains("demasiado grande"));
        assert!(plan("k", &Mutation::HashSet { field: "f".into(), value: too_big }).is_err());
        assert!(plan("", &Mutation::Delete).unwrap_err().contains("Falta"));
        assert!(plan(&"k".repeat(MAX_KEY_BYTES + 1), &Mutation::Delete).unwrap_err().contains("largo"));
        assert!(plan("k", &Mutation::SetTtl { seconds: Some(0) }).unwrap_err().contains("Eliminar"));
        assert!(plan("k", &Mutation::SetTtl { seconds: Some(u64::MAX) }).unwrap_err().contains("larga"));
        assert!(plan("z", &Mutation::ZsetAdd { member: "m".into(), score: f64::NAN }).is_err());
        assert!(plan("z", &Mutation::ZsetAdd { member: "m".into(), score: f64::INFINITY }).is_err());
        assert!(plan("x", &Mutation::StreamAdd { fields: vec![] }).unwrap_err().contains("al menos"));
        assert!(plan("x", &Mutation::StreamDelete { id: "1-0; FLUSHALL".into() }).is_err());
        assert!(plan("x", &Mutation::StreamDelete { id: String::new() }).is_err());
    }

    #[tokio::test]
    async fn nothing_is_sent_while_the_session_is_read_only() {
        let mut p: crate::models::ConnectionProfile = serde_json::from_str(
            r#"{"id":"r","name":"r","host":"127.0.0.1","port":1,"database":"","user":"","engine":"redis"}"#,
        )
        .unwrap();
        p.production = true;
        let session = super::super::session(&p).unwrap();
        // El puerto 1 no tiene servidor: si intentara escribir fallaría por conexión, no por solo lectura.
        let error = apply(&session, 0, "k", &Mutation::Delete).await.unwrap_err();
        assert!(error.contains("solo lectura"), "{error}");
    }

    #[test]
    fn mutations_arrive_from_the_interface_as_tagged_json() {
        let m: Mutation = serde_json::from_str(r#"{"op":"hashSet","field":"a","value":"1"}"#).unwrap();
        assert!(matches!(m, Mutation::HashSet { .. }));
        let m: Mutation = serde_json::from_str(r#"{"op":"setTtl","seconds":null}"#).unwrap();
        assert!(matches!(m, Mutation::SetTtl { seconds: None }));
        let m: Mutation = serde_json::from_str(r#"{"op":"setString","value":"x","keepTtl":true}"#).unwrap();
        assert!(matches!(m, Mutation::SetString { keep_ttl: true, .. }));
        let m: Mutation = serde_json::from_str(r#"{"op":"create","kind":"hash","name":"f","value":"v","seconds":60}"#).unwrap();
        assert!(matches!(m, Mutation::Create { seconds: Some(60), .. }));
        let m: Mutation = serde_json::from_str(r#"{"op":"rename","to":"b","overwrite":true}"#).unwrap();
        assert!(matches!(m, Mutation::Rename { overwrite: true, .. }));
        let m: Mutation = serde_json::from_str(r#"{"op":"setBytes","hex":"00ff","keepTtl":false}"#).unwrap();
        assert!(matches!(m, Mutation::SetBytes { keep_ttl: false, .. }));
        assert!(serde_json::from_str::<Mutation>(r#"{"op":"flushAll"}"#).is_err());
    }
}

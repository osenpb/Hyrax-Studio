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
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ApplyResult {
    /// Cuántos elementos se tocaron (0 = no había nada que cambiar).
    pub affected: u64,
    /// El id de la entrada nueva, en `StreamAdd`.
    pub id: Option<String>,
}

fn check_key(key: &str) -> Result<(), String> {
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

fn check_id(id: &str) -> Result<(), String> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit() || c == '-') {
        return Err("El id de la entrada no es válido.".to_string());
    }
    Ok(())
}

/// La orden que hace el cambio. No habla con el servidor.
pub fn plan(key: &str, mutation: &Mutation) -> Result<Cmd, String> {
    check_key(key)?;
    let mut cmd;
    match mutation {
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
            if *seconds > 10 * 365 * 24 * 3600 {
                return Err("La caducidad es demasiado larga.".to_string());
            }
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
    }
    Ok(cmd)
}

/// Aplica un cambio. Falla sin tocar nada si la sesión está en solo lectura.
pub async fn apply(session: &KvSession, db: i64, key: &str, mutation: &Mutation) -> Result<ApplyResult, String> {
    session.require_writable()?;
    let cmd = plan(key, mutation)?;
    if let Mutation::SetString { .. } = mutation {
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
        Mutation::SetString { .. } => {
            let _: String = session.run(db, &cmd).await?;
            ApplyResult { affected: 1, id: None }
        }
        Mutation::ListSet { .. } => {
            let _: String = session.run(db, &cmd).await?;
            ApplyResult { affected: 1, id: None }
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
        assert!(serde_json::from_str::<Mutation>(r#"{"op":"flushAll"}"#).is_err());
    }
}

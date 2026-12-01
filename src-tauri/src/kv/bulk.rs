//! Borrado masivo de claves por patrón, con vista previa obligatoria.
//!
//! Es lo más peligroso que ofrece el cliente de Redis, así que lleva varios topes:
//! - solo con la escritura habilitada (ventana de 10 minutos);
//! - el patrón debe tener al menos un carácter fijo (`*` solo sería un `FLUSHDB` disfrazado, y esa orden está bloqueada);
//! - nunca más de `MAX_DELETE` claves por confirmación, y el recorrido con `SCAN` tiene un tope de viajes;
//! - se borra con `UNLINK` (no detiene el servidor aunque haya claves enormes);
//! - el borrado exige el número de claves de la vista previa: si cambió, hay que ver la vista previa otra vez;
//! - en producción, además, hay que escribir el patrón y el número (`user:* 120`).

use super::KvSession;

/// Lo máximo que se borra con una confirmación.
pub const MAX_DELETE: usize = 10_000;
/// Viajes de `SCAN` por operación (con `COUNT 1000` son unos dos millones de claves recorridas).
const MAX_SCAN_CALLS: usize = 2000;
const SCAN_COUNT: u32 = 1000;
const MAX_PATTERN: usize = 512;
const SAMPLE: usize = 20;
const UNLINK_BATCH: usize = 500;
const KINDS: [&str; 6] = ["string", "list", "set", "zset", "hash", "stream"];

#[derive(Clone, Debug, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    /// Cuántas claves coinciden (con tope: ver `capped`).
    pub count: usize,
    /// Había más de `MAX_DELETE` coincidencias o el recorrido se cortó: el número es solo un mínimo.
    pub capped: bool,
    /// Las primeras coincidencias, para que se vea qué se va a borrar.
    pub sample: Vec<String>,
    pub max: usize,
}

#[derive(Clone, Debug, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Deleted {
    pub deleted: usize,
}

/// El patrón debe nombrar algo: al menos un carácter que no sea comodín.
pub fn check_pattern(pattern: &str) -> Result<&str, String> {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return Err("Escribe un patrón (por ejemplo user:*).".to_string());
    }
    if pattern.len() > MAX_PATTERN {
        return Err(format!("El patrón es demasiado largo (máximo {MAX_PATTERN} caracteres)."));
    }
    // Un `\*` escapado sí cuenta como carácter fijo; `*`, `?` y `[...]` solos no.
    let mut chars = pattern.chars();
    let mut fixed = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if chars.next().is_some() {
                    fixed = true;
                }
            }
            '*' | '?' | '[' | ']' => {}
            _ => fixed = true,
        }
    }
    if !fixed {
        return Err("El patrón debe incluir al menos un carácter fijo: con solo comodines borraría toda la base.".to_string());
    }
    Ok(pattern)
}

/// Lo que hay que escribir en producción para confirmar: el patrón y el número de claves.
pub fn confirm_text(pattern: &str, count: usize) -> String {
    format!("{} {count}", pattern.trim())
}

struct Found {
    keys: Vec<Vec<u8>>,
    /// Se llegó al tope de claves o de viajes: hay más (o no se sabe).
    capped: bool,
}

/// Recorre con `SCAN` y reúne las claves que coinciden, hasta `MAX_DELETE + 1` (así se sabe que se pasó).
async fn collect(session: &KvSession, db: i64, pattern: &str, kind: Option<&str>) -> Result<Found, String> {
    if let Some(kind) = kind {
        if !KINDS.contains(&kind) {
            return Err("Tipo de clave no válido.".to_string());
        }
    }
    let mut keys: Vec<Vec<u8>> = Vec::new();
    let mut cursor: u64 = 0;
    for _ in 0..MAX_SCAN_CALLS {
        let mut cmd = redis::cmd("SCAN");
        cmd.arg(cursor).arg("MATCH").arg(pattern).arg("COUNT").arg(SCAN_COUNT);
        if let Some(kind) = kind {
            cmd.arg("TYPE").arg(kind);
        }
        let (next, page): (u64, Vec<Vec<u8>>) = session.run(db, &cmd).await?;
        keys.extend(page);
        if keys.len() > MAX_DELETE {
            keys.truncate(MAX_DELETE + 1);
            return Ok(Found { keys, capped: true });
        }
        cursor = next;
        if cursor == 0 {
            return Ok(Found { keys, capped: false });
        }
    }
    Ok(Found { keys, capped: true })
}

/// Cuántas claves coinciden y una muestra. No escribe nada, así que funciona en solo lectura.
pub async fn preview(session: &KvSession, db: i64, pattern: &str, kind: Option<&str>) -> Result<Preview, String> {
    let pattern = check_pattern(pattern)?;
    let found = collect(session, db, pattern, kind).await?;
    let over = found.keys.len() > MAX_DELETE;
    let count = found.keys.len().min(MAX_DELETE);
    let sample = found.keys.iter().take(SAMPLE).map(|k| String::from_utf8_lossy(k).into_owned()).collect();
    Ok(Preview { count, capped: found.capped || over, sample, max: MAX_DELETE })
}

/// Borra las claves que coinciden. `expected` es el número de la vista previa: si ya no coincide, no se borra nada.
pub async fn delete(
    session: &KvSession,
    db: i64,
    pattern: &str,
    kind: Option<&str>,
    expected: usize,
    confirm: Option<&str>,
) -> Result<Deleted, String> {
    crate::dropping::refuse_in_production(session.production)?;
    session.require_writable()?;
    let pattern = check_pattern(pattern)?;
    if expected == 0 {
        return Err("No hay claves que borrar.".to_string());
    }
    if expected > MAX_DELETE {
        return Err(format!("Son demasiadas claves: se borran como mucho {MAX_DELETE} por confirmación. Afina el patrón."));
    }
    if session.production {
        let wanted = confirm_text(pattern, expected);
        if confirm.map(str::trim) != Some(wanted.as_str()) {
            return Err(format!("En producción hay que escribir «{wanted}» para borrar."));
        }
    }
    let found = collect(session, db, pattern, kind).await?;
    if found.capped || found.keys.len() != expected {
        return Err("Las claves que coinciden cambiaron desde la vista previa: vuelve a mirarla antes de borrar.".to_string());
    }
    let mut deleted = 0usize;
    for batch in found.keys.chunks(UNLINK_BATCH) {
        let mut cmd = redis::cmd("UNLINK");
        for key in batch {
            cmd.arg(key.as_slice());
        }
        deleted += session.run::<u64>(db, &cmd).await? as usize;
    }
    Ok(Deleted { deleted })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_needs_at_least_one_fixed_character() {
        assert_eq!(check_pattern(" user:* ").unwrap(), "user:*");
        assert!(check_pattern("").is_err());
        for only_wildcards in ["*", "**", "?", "[*]", "*?*", "\\"] {
            assert!(check_pattern(only_wildcards).unwrap_err().contains("carácter fijo"), "{only_wildcards}");
        }
        // Un comodín escapado es un carácter fijo.
        assert!(check_pattern("\\*").is_ok());
        assert!(check_pattern(&"a".repeat(MAX_PATTERN + 1)).unwrap_err().contains("largo"));
    }

    #[test]
    fn production_asks_for_the_pattern_and_the_count() {
        assert_eq!(confirm_text(" user:* ", 120), "user:* 120");
    }
}

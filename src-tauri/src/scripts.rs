// Carpeta de scripts guardados. El usuario elige la carpeta con el diálogo nativo y solo dentro de ella se lee,
// escribe y borra, por nombre de archivo (sin subcarpetas ni rutas): así la interfaz web no puede tocar otras rutas.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::files::{decode_text, MAX_SQL_BYTES};

const FILE: &str = "scripts.json";
const MAX_LISTED: usize = 2000;
const MAX_NAME: usize = 120;

#[derive(Serialize, Deserialize, Default)]
struct Stored {
    dir: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptInfo {
    pub name: String,
    pub size: u64,
    /// Última modificación en milisegundos desde 1970 (0 si no se conoce).
    pub modified: u64,
}

pub fn saved_dir(config: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(config.join(FILE)).ok()?;
    let stored: Stored = serde_json::from_str(&text).ok()?;
    stored.dir.map(PathBuf::from).filter(|d| d.is_dir())
}

pub fn set_dir(config: &Path, dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(config).map_err(|e| format!("No se pudo guardar la carpeta de scripts: {e}"))?;
    let stored = Stored { dir: Some(dir.to_string_lossy().into_owned()) };
    let text = serde_json::to_string_pretty(&stored).map_err(|e| e.to_string())?;
    std::fs::write(config.join(FILE), text).map_err(|e| format!("No se pudo guardar la carpeta de scripts: {e}"))
}

/// Nombre de archivo válido para un script: sin rutas ni caracteres prohibidos en Windows; se añade `.sql` si falta.
pub fn clean_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    let name = if name.to_lowercase().ends_with(".sql") { name.to_string() } else { format!("{name}.sql") };
    let stem = &name[..name.len() - 4];
    let bad = stem.is_empty()
        || name.chars().count() > MAX_NAME
        || name.chars().any(|c| c.is_control() || "\\/:*?\"<>|".contains(c))
        || stem.ends_with(['.', ' '])
        || stem.starts_with('.');
    let reserved = ["con", "prn", "aux", "nul"].contains(&stem.to_lowercase().as_str())
        || (stem.len() == 4
            && (stem.to_lowercase().starts_with("com") || stem.to_lowercase().starts_with("lpt"))
            && stem.as_bytes()[3].is_ascii_digit());
    if bad || reserved {
        return Err("El nombre del script no es válido.".to_string());
    }
    Ok(name)
}

fn path_of(dir: &Path, name: &str) -> Result<PathBuf, String> {
    Ok(dir.join(clean_name(name)?))
}

pub async fn list(dir: &Path) -> Result<Vec<ScriptInfo>, String> {
    let mut entries = tokio::fs::read_dir(dir)
        .await
        .map_err(|e| format!("No se pudo leer la carpeta de scripts: {e}"))?;
    let mut out = Vec::new();
    while let Some(entry) = entries.next_entry().await.map_err(|e| e.to_string())? {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if !file_name.to_lowercase().ends_with(".sql") {
            continue;
        }
        let Ok(meta) = entry.metadata().await else { continue };
        if !meta.is_file() {
            continue;
        }
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        out.push(ScriptInfo { name: file_name, size: meta.len(), modified });
        if out.len() >= MAX_LISTED {
            break;
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(out)
}

pub async fn read(dir: &Path, name: &str) -> Result<String, String> {
    let path = path_of(dir, name)?;
    let meta = tokio::fs::metadata(&path).await.map_err(|_| "El script no existe.".to_string())?;
    if meta.len() > MAX_SQL_BYTES {
        return Err(format!("El script pesa {:.1} MB y el máximo es {} MB.", meta.len() as f64 / 1_048_576.0, MAX_SQL_BYTES / 1_048_576));
    }
    let bytes = tokio::fs::read(&path).await.map_err(|e| format!("No se pudo leer el archivo: {e}"))?;
    decode_text(bytes)
}

/// Guarda el script; si ya existe, solo se reemplaza con `overwrite`.
pub async fn write(dir: &Path, name: &str, content: &str, overwrite: bool) -> Result<String, String> {
    if content.len() > crate::files::MAX_SAVE_BYTES {
        return Err("El contenido es demasiado grande para guardarlo.".to_string());
    }
    let clean = clean_name(name)?;
    let path = dir.join(&clean);
    if !overwrite && tokio::fs::metadata(&path).await.is_ok() {
        return Err("Ya existe un script con ese nombre.".to_string());
    }
    tokio::fs::write(&path, content.as_bytes())
        .await
        .map_err(|e| format!("No se pudo guardar el archivo: {e}"))?;
    Ok(clean)
}

pub async fn delete(dir: &Path, name: &str) -> Result<(), String> {
    let path = path_of(dir, name)?;
    tokio::fs::remove_file(&path).await.map_err(|e| format!("No se pudo borrar el script: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hyrax-scripts-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn names_cannot_leave_the_folder_or_break_windows() {
        assert_eq!(clean_name("informe").unwrap(), "informe.sql");
        assert_eq!(clean_name("  Informe.SQL ").unwrap(), "Informe.SQL");
        for bad in ["", ".sql", "../x", "a/b", "a\\b", "c:x", "nul", "COM1", "lpt3.sql", "a?", "a\nb", ".oculto", "punto.", "x ".repeat(80).as_str()] {
            assert!(clean_name(bad).is_err(), "{bad:?} should be refused");
        }
        assert!(clean_name("com10").is_ok());
    }

    #[test]
    fn the_folder_is_remembered_only_while_it_exists() {
        let config = temp("cfg");
        let scripts = temp("remember");
        assert!(saved_dir(&config).is_none());
        set_dir(&config, &scripts).unwrap();
        assert_eq!(saved_dir(&config), Some(scripts.clone()));
        std::fs::remove_dir_all(&scripts).unwrap();
        assert!(saved_dir(&config).is_none());
    }

    #[tokio::test]
    async fn lists_reads_writes_and_deletes_by_name() {
        let dir = temp("crud");
        std::fs::write(dir.join("otro.txt"), "no").unwrap();
        std::fs::create_dir(dir.join("sub.sql")).unwrap();
        assert!(list(&dir).await.unwrap().is_empty());

        assert_eq!(write(&dir, "b", "select 2;", false).await.unwrap(), "b.sql");
        write(&dir, "A.sql", "select 1;", false).await.unwrap();
        let names: Vec<_> = list(&dir).await.unwrap().into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["A.sql", "b.sql"]);
        assert_eq!(read(&dir, "b").await.unwrap(), "select 2;");

        assert!(write(&dir, "b", "x", false).await.unwrap_err().contains("Ya existe"));
        write(&dir, "b", "select 3;", true).await.unwrap();
        assert_eq!(read(&dir, "b.sql").await.unwrap(), "select 3;");

        assert!(read(&dir, "../fuera").await.is_err());
        assert!(read(&dir, "no-existe").await.is_err());
        delete(&dir, "b").await.unwrap();
        assert!(delete(&dir, "b").await.is_err());
        assert_eq!(list(&dir).await.unwrap().len(), 1);
    }
}

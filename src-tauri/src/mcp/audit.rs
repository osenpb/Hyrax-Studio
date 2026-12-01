//! Registro de auditoría del acceso para IA: un archivo local de líneas JSON. Guarda qué se pidió y cuántas filas
//! salieron, **nunca los datos devueltos**. Si no se puede escribir, el acceso falla (sin registro no hay acceso).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

const MAX_BYTES: u64 = 2 * 1024 * 1024;
const MAX_QUERY_CHARS: usize = 2000;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub ts_ms: u64,
    /// Alias de la conexión, o «-» si la herramienta no usa ninguna.
    pub connection: String,
    pub tool: String,
    pub query: Option<String>,
    /// `ok`, `denied` o `error`.
    pub outcome: String,
    pub rows: Option<u64>,
}

impl Entry {
    pub fn new(connection: &str, tool: &str, query: Option<&str>, outcome: &str, rows: Option<u64>) -> Entry {
        let ts_ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        Entry {
            ts_ms,
            connection: connection.to_string(),
            tool: tool.to_string(),
            query: query.map(|q| q.chars().take(MAX_QUERY_CHARS).collect()),
            outcome: outcome.to_string(),
            rows,
        }
    }
}

pub struct Audit {
    path: PathBuf,
    lock: Mutex<()>,
}

impl Audit {
    pub fn new(path: PathBuf) -> Audit {
        Audit { path, lock: Mutex::new(()) }
    }

    pub fn record(&self, entry: &Entry) -> Result<(), String> {
        let _guard = self.lock.lock().unwrap();
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("No se pudo escribir la auditoría: {e}"))?;
        }
        if fs::metadata(&self.path).map(|m| m.len() >= MAX_BYTES).unwrap_or(false) {
            let _ = fs::rename(&self.path, self.path.with_extension("log.1"));
        }
        let mut line = serde_json::to_string(entry).map_err(|e| e.to_string())?;
        line.push('\n');
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .and_then(|mut f| f.write_all(line.as_bytes()))
            .map_err(|e| format!("No se pudo escribir la auditoría: {e}"))
    }

    /// Las últimas `n` entradas, de la más nueva a la más antigua.
    pub fn latest(&self, n: usize) -> Vec<Entry> {
        let _guard = self.lock.lock().unwrap();
        let text = fs::read_to_string(&self.path).unwrap_or_default();
        let mut all: Vec<Entry> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        all.reverse();
        all.truncate(n);
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hyrax-audit-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir.join("mcp-audit.log")
    }

    #[test]
    fn records_and_reads_back_newest_first() {
        let path = temp("basic");
        let audit = Audit::new(path.clone());
        assert!(audit.latest(10).is_empty());
        audit.record(&Entry::new("erp", "run_query", Some("SELECT 1"), "ok", Some(1))).unwrap();
        audit.record(&Entry::new("erp", "run_query", Some("DROP TABLE t"), "denied", None)).unwrap();
        let got = audit.latest(10);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].outcome, "denied");
        assert_eq!(got[1].rows, Some(1));
        assert_eq!(audit.latest(1).len(), 1);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn long_queries_are_cut_and_the_file_has_no_row_data() {
        let path = temp("cut");
        let audit = Audit::new(path.clone());
        audit.record(&Entry::new("erp", "run_query", Some(&"x".repeat(5000)), "ok", Some(3))).unwrap();
        assert_eq!(audit.latest(1)[0].query.as_ref().unwrap().chars().count(), MAX_QUERY_CHARS);
        let raw = fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("password") && raw.lines().count() == 1);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn rotates_when_the_file_is_big_and_keeps_one_previous() {
        let path = temp("rotate");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, vec![b'a'; MAX_BYTES as usize]).unwrap();
        let audit = Audit::new(path.clone());
        audit.record(&Entry::new("erp", "ping", None, "ok", None)).unwrap();
        assert!(path.with_extension("log.1").exists());
        assert_eq!(audit.latest(10).len(), 1);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_failed_write_is_an_error_not_silence() {
        // La «carpeta» del registro es un archivo: no se puede crear.
        let path = temp("fail");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let blocker = path.parent().unwrap().join("blocker");
        fs::write(&blocker, b"x").unwrap();
        let audit = Audit::new(blocker.join("mcp-audit.log"));
        assert!(audit.record(&Entry::new("erp", "ping", None, "ok", None)).unwrap_err().contains("auditoría"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}

//! Transacción manual del editor SQL: se ejecutan sentencias, se mira el efecto y se confirma o se revierte.
//!
//! Cada transacción abre su propia conexión, para que ninguna otra operación de la aplicación (guardar filas,
//! importar, explorar tablas) caiga dentro de ella ni la confirme sin querer. Si la conexión se suelta, el servidor
//! revierte; y si queda olvidada, la cierra él mismo por inactividad.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::db::{self, Session};
use crate::models::{ConnectionProfile, QueryOutput};

const IDLE_SECS: u64 = 600;
const IDLE_SECS_PRODUCTION: u64 = 300;

const CLOSED: &str = "La transacción se cerró (por inactividad o por perder la conexión): no se guardó nada.";
const FAILED: &str = "La transacción tenía un error y no se pudo confirmar: se revirtió y no se guardó nada.";

pub struct ManualTransaction {
    pub session: Session,
    /// Clave `id::base` de la sesión desde la que se abrió: manda sobre si todavía se puede escribir.
    pub origin: String,
}

#[derive(Default)]
pub struct Transactions {
    next: AtomicU64,
    open: Mutex<HashMap<String, Arc<ManualTransaction>>>,
}

impl Transactions {
    pub fn add(&self, transaction: ManualTransaction) -> String {
        let id = format!("tx{}", self.next.fetch_add(1, Ordering::SeqCst) + 1);
        self.open.lock().unwrap().insert(id.clone(), Arc::new(transaction));
        id
    }

    pub fn get(&self, id: &str) -> Result<Arc<ManualTransaction>, String> {
        self.open.lock().unwrap().get(id).cloned().ok_or_else(|| CLOSED.to_string())
    }

    pub fn take(&self, id: &str) -> Option<Arc<ManualTransaction>> {
        self.open.lock().unwrap().remove(id)
    }

    /// Cierra (y con ello revierte) las transacciones de una sesión `id::base` o de toda una conexión `id`.
    pub fn drop_of(&self, key: &str) {
        let prefix = format!("{key}::");
        self.open.lock().unwrap().retain(|_, t| t.origin != key && !t.origin.starts_with(&prefix));
    }

    pub fn clear(&self) {
        self.open.lock().unwrap().clear();
    }
}

pub fn idle_secs(production: bool) -> u64 {
    if production {
        IDLE_SECS_PRODUCTION
    } else {
        IDLE_SECS
    }
}

/// Abre la conexión aparte, en escritura, y empieza la transacción.
pub async fn begin(profile: &ConnectionProfile) -> Result<Session, String> {
    let session = db::connect(profile).await?;
    db::apply_mode(&session, false).await?;
    let idle = idle_secs(session.production) * 1000;
    session
        .client
        .batch_execute(&format!("SET idle_in_transaction_session_timeout = {idle}"))
        .await
        .map_err(db::err)?;
    session.client.batch_execute("BEGIN").await.map_err(db::err)?;
    Ok(session)
}

/// Lo que no se puede ejecutar dentro: terminar la transacción desde el texto, o destruir en producción.
pub fn check_statement(production: bool, sql: &str) -> Result<(), String> {
    if let Some(word) = crate::sqlscan::transaction_control(sql) {
        return Err(format!(
            "En una transacción manual no se escriben sentencias de control ({word}): usa los botones Confirmar cambios o Revertir."
        ));
    }
    db::refuse_destructive_in_production(production, sql)
}

/// ¿Sigue la transacción en condiciones de confirmarse? Tras un error, PostgreSQL rechaza todo hasta revertir.
async fn usable(session: &Session) -> bool {
    session.client.batch_execute("SELECT 1").await.is_ok()
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransactionRun {
    pub output: Option<QueryOutput>,
    pub error: Option<String>,
    /// La transacción quedó inservible: solo se puede revertir.
    pub aborted: bool,
}

pub async fn run(session: &Session, sql: &str, limit: usize, timeout_ms: u64) -> Result<TransactionRun, String> {
    let _gate = session.gate.write().await;
    check_statement(session.production, sql)?;
    if session.client.is_closed() {
        return Err(CLOSED.to_string());
    }
    let timeout_ms = db::effective_timeout(session, timeout_ms);
    let outcome = db::run_sql(session, sql, limit, timeout_ms).await;
    let aborted = !usable(session).await;
    if session.client.is_closed() {
        return Err(CLOSED.to_string());
    }
    Ok(match outcome {
        Ok(output) => TransactionRun { output: Some(output), error: None, aborted },
        Err(error) => TransactionRun { output: None, error: Some(error), aborted },
    })
}

/// Confirma o revierte. Confirmar una transacción con errores sería un `ROLLBACK` silencioso, así que se avisa.
pub async fn finish(session: &Session, commit: bool) -> Result<(), String> {
    let _gate = session.gate.write().await;
    if session.client.is_closed() {
        return if commit { Err(CLOSED.to_string()) } else { Ok(()) };
    }
    if !commit {
        // Aunque fallara, soltar la conexión revierte.
        let _ = session.client.batch_execute("ROLLBACK").await;
        return Ok(());
    }
    if !usable(session).await {
        let _ = session.client.batch_execute("ROLLBACK").await;
        return Err(FAILED.to_string());
    }
    session.client.batch_execute("COMMIT").await.map_err(db::err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_cannot_end_the_transaction_by_itself() {
        for sql in ["COMMIT", "select 1; rollback", "BEGIN", "end", "savepoint a", "prepare transaction 'x'"] {
            assert!(check_statement(false, sql).is_err(), "{sql}");
        }
        assert!(check_statement(false, "UPDATE t SET a = 'commit' -- rollback").is_ok());
        assert!(check_statement(false, "DELETE FROM t WHERE id = 1").is_ok());
        assert!(check_statement(true, "DELETE FROM t WHERE id = 1").is_err());
    }

    #[test]
    fn production_gives_up_on_a_forgotten_transaction_sooner() {
        assert!(idle_secs(true) < idle_secs(false));
    }

    /// Necesita un PostgreSQL desechable (`HYRAX_WRITE_TEST_*`): escribe en él.
    #[tokio::test]
    #[ignore]
    async fn changes_are_only_visible_outside_after_confirming() {
        let profile = crate::testing::profile(false);
        let outside = db::connect(&profile).await.unwrap();
        db::apply_mode(&outside, false).await.unwrap();
        outside
            .client
            .batch_execute("DROP TABLE IF EXISTS hyrax_tx_test; CREATE TABLE hyrax_tx_test (id int PRIMARY KEY)")
            .await
            .unwrap();
        let count = || async {
            outside.client.query_one("SELECT count(*) FROM hyrax_tx_test", &[]).await.unwrap().get::<_, i64>(0)
        };

        let tx = begin(&profile).await.unwrap();
        let done = run(&tx, "INSERT INTO hyrax_tx_test VALUES (1)", 10, 5000).await.unwrap();
        assert!(done.error.is_none() && !done.aborted);
        assert_eq!(count().await, 0);
        finish(&tx, false).await.unwrap();
        assert_eq!(count().await, 0);

        let tx = begin(&profile).await.unwrap();
        run(&tx, "INSERT INTO hyrax_tx_test VALUES (2)", 10, 5000).await.unwrap();
        finish(&tx, true).await.unwrap();
        assert_eq!(count().await, 1);

        let tx = begin(&profile).await.unwrap();
        run(&tx, "INSERT INTO hyrax_tx_test VALUES (3)", 10, 5000).await.unwrap();
        let failed = run(&tx, "INSERT INTO hyrax_tx_test VALUES (2)", 10, 5000).await.unwrap();
        assert!(failed.error.is_some() && failed.aborted);
        assert_eq!(finish(&tx, true).await.unwrap_err(), FAILED);
        assert_eq!(count().await, 1);

        outside.client.batch_execute("DROP TABLE hyrax_tx_test").await.unwrap();
    }

    /// Necesita un PostgreSQL desechable (`HYRAX_WRITE_TEST_*`): escribe en él.
    #[tokio::test]
    #[ignore]
    async fn a_forgotten_cancelled_or_dropped_transaction_saves_nothing() {
        let profile = crate::testing::profile(false);
        let outside = db::connect(&profile).await.unwrap();
        db::apply_mode(&outside, false).await.unwrap();
        outside
            .client
            .batch_execute(
                "DROP TABLE IF EXISTS hyrax_tx_child, hyrax_tx_idle; \
                 CREATE TABLE hyrax_tx_idle (id int PRIMARY KEY); \
                 CREATE TABLE hyrax_tx_child (id int REFERENCES hyrax_tx_idle DEFERRABLE INITIALLY DEFERRED)",
            )
            .await
            .unwrap();
        let count = |table: &'static str| {
            let outside = &outside;
            async move {
                let sql = format!("SELECT count(*) FROM {table}");
                outside.client.query_one(&sql, &[]).await.unwrap().get::<_, i64>(0)
            }
        };

        // Olvidada: el servidor la cierra y confirmar lo dice claramente.
        let tx = begin(&profile).await.unwrap();
        run(&tx, "INSERT INTO hyrax_tx_idle VALUES (1)", 10, 5000).await.unwrap();
        tx.client.batch_execute("SET idle_in_transaction_session_timeout = 300").await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        assert_eq!(finish(&tx, true).await.unwrap_err(), CLOSED);
        assert_eq!(count("hyrax_tx_idle").await, 0);

        // Cancelada a media consulta: queda abortada y solo se puede revertir.
        let tx = Arc::new(begin(&profile).await.unwrap());
        run(&tx, "INSERT INTO hyrax_tx_idle VALUES (2)", 10, 5000).await.unwrap();
        let running = {
            let tx = tx.clone();
            tokio::spawn(async move { run(&tx, "SELECT pg_sleep(20)", 10, 30_000).await })
        };
        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        db::cancel(&tx).await.unwrap();
        let cancelled = running.await.unwrap().unwrap();
        assert!(cancelled.aborted && cancelled.error.is_some(), "{cancelled:?}");
        finish(&tx, false).await.unwrap();
        assert_eq!(count("hyrax_tx_idle").await, 0);

        // Un error que solo aparece al confirmar (clave foránea diferida) se informa y no guarda nada.
        let tx = begin(&profile).await.unwrap();
        run(&tx, "INSERT INTO hyrax_tx_child VALUES (99)", 10, 5000).await.unwrap();
        assert!(finish(&tx, true).await.is_err());
        assert_eq!(count("hyrax_tx_child").await, 0);

        // Soltar la conexión (cerrar la app o desconectar) revierte.
        let tx = begin(&profile).await.unwrap();
        run(&tx, "INSERT INTO hyrax_tx_idle VALUES (3)", 10, 5000).await.unwrap();
        drop(tx);
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        assert_eq!(count("hyrax_tx_idle").await, 0);

        // Un resultado enorme se corta; sea cual sea el estado en que quede, se informa con verdad.
        let tx = begin(&profile).await.unwrap();
        run(&tx, "INSERT INTO hyrax_tx_idle VALUES (4)", 10, 5000).await.unwrap();
        let big = run(&tx, "SELECT * FROM generate_series(1, 2000000)", 10, 30_000).await.unwrap();
        let committed = finish(&tx, true).await;
        assert_eq!(committed.is_ok(), !big.aborted, "{committed:?}");
        assert_eq!(count("hyrax_tx_idle").await, i64::from(committed.is_ok()));

        outside.client.batch_execute("DROP TABLE hyrax_tx_child, hyrax_tx_idle").await.unwrap();
    }
}

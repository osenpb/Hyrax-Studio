//! Avisos del editor SQL: se le pide al servidor que **prepare** la sentencia, sin ejecutarla. PostgreSQL comprueba
//! entonces la sintaxis y que tablas, columnas, funciones y tipos existan, así que no hay que imitar sus reglas.

use tokio_postgres::error::{ErrorPosition, SqlState};
use tokio_postgres::SimpleQueryMessage;

use crate::db::{self, Session};

/// Un repaso nunca debe hacer esperar a la sesión: si hay un bloqueo, se abandona.
const CHECK_TIMEOUT_MS: u64 = 3000;

#[derive(Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlProblem {
    pub message: String,
    /// Carácter donde está el error, contando desde 1, si el servidor lo dice.
    pub position: Option<u32>,
}

/// Solo se preparan sentencias sueltas de datos: las demás no se comprueban al preparar.
pub fn checkable(sql: &str) -> bool {
    const KINDS: [&str; 8] = ["select", "with", "insert", "update", "delete", "merge", "values", "table"];
    crate::sqlscan::statement_count(sql) == 1 && KINDS.contains(&crate::sqlscan::first_keyword(sql).as_str())
}

/// ¿Está la sesión fuera de un bloque `BEGIN … COMMIT`? Dentro, un repaso fallido dejaría abortada la transacción
/// que el usuario abrió a mano. Va por el protocolo simple: fuera de un bloque, la hora de la transacción y la de la
/// sentencia son la misma. Con el protocolo extendido difieren siempre, porque ejecutar renueva la de la sentencia.
async fn outside_transaction(session: &Session) -> bool {
    let Ok(messages) = session.client.simple_query("SELECT now() = statement_timestamp()").await else {
        return false;
    };
    messages.iter().any(|m| matches!(m, SimpleQueryMessage::Row(row) if row.get(0) == Some("t")))
}

/// `None` si la sentencia está bien o si no se puede comprobar sin molestar.
pub async fn check(session: &Session, sql: &str) -> Result<Option<SqlProblem>, String> {
    if !checkable(sql) {
        return Ok(None);
    }
    let Ok(_gate) = session.gate.try_write() else {
        return Ok(None);
    };
    if !outside_transaction(session).await {
        return Ok(None);
    }
    // El límite se devuelve a como estaba: el resto de operaciones de la sesión no deben heredar este.
    let previous: String = session.client.query_one("SHOW statement_timeout", &[]).await.map_err(db::err)?.get(0);
    db::set_timeout(&session.client, CHECK_TIMEOUT_MS).await?;
    let prepared = session.client.prepare(sql).await;
    session
        .client
        .execute("SELECT set_config('statement_timeout', $1, false)", &[&previous])
        .await
        .map_err(db::err)?;
    let Err(error) = prepared else {
        return Ok(None);
    };
    let Some(found) = error.as_db_error() else {
        return Ok(None);
    };
    // La clase 42 son los errores del propio texto; un parámetro sin tipo (42P18) no lo es del usuario.
    if !found.code().code().starts_with("42") || found.code() == &SqlState::INDETERMINATE_DATATYPE {
        return Ok(None);
    }
    let mut message = found.message().to_string();
    if let Some(hint) = found.hint() {
        message.push_str(&format!(" — {hint}"));
    }
    let position = match found.position() {
        Some(ErrorPosition::Original(at)) => Some(*at),
        _ => None,
    };
    Ok(Some(SqlProblem { message, position }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_single_data_statements_are_checked() {
        for sql in ["SELECT 1", "-- nota\nwith a as (select 1) select * from a", "UPDATE t SET a = 1", "select ';' as x;"] {
            assert!(checkable(sql), "{sql}");
        }
        for sql in ["", "CREATE TABLE t (id int)", "SELECT 1; SELECT 2", "BEGIN", "DO $$ BEGIN END $$"] {
            assert!(!checkable(sql), "{sql}");
        }
    }

    /// Necesita un PostgreSQL desechable (`HYRAX_WRITE_TEST_*`): crea y borra una tabla.
    #[tokio::test]
    #[ignore]
    async fn the_server_reports_what_does_not_exist_without_running_anything() {
        let session = db::connect(&crate::testing::profile(true)).await.unwrap();
        db::set_timeout(&session.client, 42_000).await.unwrap();
        assert_eq!(check(&session, "SELECT 1").await.unwrap(), None);
        let kept: String = session.client.query_one("SHOW statement_timeout", &[]).await.unwrap().get(0);
        assert_eq!(kept, "42s");
        let missing = check(&session, "SELECT nada FROM pg_class").await.unwrap().unwrap();
        assert!(missing.message.contains("nada"));
        assert_eq!(missing.position, Some(8));
        // Los parámetros posicionales no son un error, y una sentencia correcta con varios tampoco.
        assert_eq!(check(&session, "SELECT * FROM pg_class WHERE relname = $1").await.unwrap(), None);
        let table = check(&session, "SELECT * FROM no_existe").await.unwrap().unwrap();
        assert_eq!(table.position, Some(15));
        // Dentro de una transacción abierta a mano no se repasa, y la transacción sigue sana.
        session.client.batch_execute("BEGIN").await.unwrap();
        assert_eq!(check(&session, "SELECT nada FROM pg_class").await.unwrap(), None);
        session.client.batch_execute("SELECT 1; ROLLBACK").await.unwrap();
        // Al cerrarla vuelve a repasar; y una escritura incorrecta o correcta se repasa sin ejecutarse.
        assert!(check(&session, "SELECT nada FROM pg_class").await.unwrap().is_some());
        db::apply_mode(&session, false).await.unwrap();
        session.client.batch_execute("DROP TABLE IF EXISTS hyrax_check_test; CREATE TABLE hyrax_check_test (id int)").await.unwrap();
        assert_eq!(check(&session, "INSERT INTO hyrax_check_test VALUES (1)").await.unwrap(), None);
        assert!(check(&session, "UPDATE hyrax_check_test SET nada = 1").await.unwrap().is_some());
        let rows = session.client.query_one("SELECT count(*) FROM hyrax_check_test", &[]).await.unwrap();
        assert_eq!(rows.get::<_, i64>(0), 0);
        session.client.batch_execute("DROP TABLE hyrax_check_test").await.unwrap();
    }
}

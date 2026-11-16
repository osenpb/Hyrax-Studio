//! Operaciones (etapa 13): monitor de sesiones y bloqueos, estadísticas de tablas e índices, tamaños de bases,
//! roles, privilegios y extensiones. Todas las vistas son consultas fijas de solo lectura sobre el catálogo y las
//! vistas de estadísticas: no reciben texto del usuario. Lo único que actúa es cancelar o terminar una sesión.

use crate::db::{self, err, Session};
use crate::models::ResultSet;

/// Filas máximas por vista.
const MAX_ROWS: usize = 2_000;
const TIMEOUT_MS: u64 = 30_000;

/// Consulta compacta (una sola línea) del texto de una sentencia.
const COMPACT: &str = "left(regexp_replace(%s, '\\s+', ' ', 'g'), 400)";

fn compact(column: &str) -> String {
    COMPACT.replace("%s", column)
}

/// SQL fijo de cada vista, o `None` si el nombre no existe.
fn view_sql(view: &str) -> Option<String> {
    let sql = match view {
        "sessions" => format!(
            "SELECT a.pid, a.datname AS database, a.usename AS \"user\", a.application_name AS application, \
                    a.client_addr::text AS client, a.state, \
                    CASE WHEN a.wait_event IS NULL THEN NULL ELSE a.wait_event_type || ':' || a.wait_event END AS wait, \
                    date_trunc('second', now() - a.query_start)::text AS query_age, \
                    date_trunc('second', now() - a.xact_start)::text AS transaction_age, \
                    NULLIF(pg_blocking_pids(a.pid)::text, '{{}}') AS blocked_by, \
                    {} AS query \
             FROM pg_stat_activity a \
             WHERE a.pid <> pg_backend_pid() AND a.backend_type = 'client backend' \
             ORDER BY (a.state = 'active') DESC, a.query_start NULLS LAST",
            compact("a.query")
        ),
        "blocking" => format!(
            "SELECT blocked.pid AS blocked_pid, blocked.usename AS blocked_user, \
                    date_trunc('second', now() - blocked.query_start)::text AS waiting_for, \
                    {} AS blocked_query, \
                    blocker.pid AS blocking_pid, blocker.usename AS blocking_user, blocker.state AS blocking_state, \
                    date_trunc('second', now() - blocker.xact_start)::text AS blocking_transaction_age, \
                    {} AS blocking_query \
             FROM pg_stat_activity blocked \
             CROSS JOIN LATERAL unnest(pg_blocking_pids(blocked.pid)) AS b(pid) \
             JOIN pg_stat_activity blocker ON blocker.pid = b.pid \
             ORDER BY blocked.query_start",
            compact("blocked.query"),
            compact("blocker.query")
        ),
        "locks" => format!(
            "SELECT l.pid, a.usename AS \"user\", l.locktype, l.mode, l.granted, \
                    (SELECT n.nspname || '.' || c.relname FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                     WHERE c.oid = l.relation) AS relation, \
                    a.state, {} AS query \
             FROM pg_locks l JOIN pg_stat_activity a ON a.pid = l.pid \
             WHERE l.pid <> pg_backend_pid() AND l.locktype <> 'virtualxid' \
               AND (l.database IS NULL OR l.database = (SELECT oid FROM pg_database WHERE datname = current_database())) \
             ORDER BY l.granted, l.pid, l.locktype",
            compact("a.query")
        ),
        "tables" => "SELECT s.schemaname AS schema, s.relname AS \"table\", s.n_live_tup AS live_rows, \
                    s.n_dead_tup AS dead_rows, \
                    round(100.0 * s.n_dead_tup / NULLIF(s.n_live_tup + s.n_dead_tup, 0), 1) AS dead_pct, \
                    pg_size_pretty(pg_total_relation_size(s.relid)) AS total_size, \
                    pg_size_pretty(pg_relation_size(s.relid)) AS table_size, \
                    pg_size_pretty(pg_indexes_size(s.relid)) AS indexes_size, \
                    pg_total_relation_size(s.relid) AS total_bytes, \
                    s.seq_scan, s.idx_scan, \
                    date_trunc('second', COALESCE(s.last_autovacuum, s.last_vacuum))::text AS last_vacuum, \
                    date_trunc('second', COALESCE(s.last_autoanalyze, s.last_analyze))::text AS last_analyze \
             FROM pg_stat_user_tables s ORDER BY pg_total_relation_size(s.relid) DESC"
            .to_string(),
        "indexes" => "SELECT s.schemaname AS schema, s.relname AS \"table\", s.indexrelname AS \"index\", \
                    pg_size_pretty(pg_relation_size(s.indexrelid)) AS size, \
                    pg_relation_size(s.indexrelid) AS size_bytes, \
                    s.idx_scan AS scans, s.idx_tup_read AS tuples_read, \
                    CASE WHEN i.indisprimary THEN 'primary key' WHEN i.indisunique THEN 'unique' ELSE '' END AS kind, \
                    CASE WHEN s.idx_scan = 0 AND NOT i.indisunique AND NOT i.indisprimary THEN 'unused' ELSE '' END AS usage \
             FROM pg_stat_user_indexes s JOIN pg_index i ON i.indexrelid = s.indexrelid \
             ORDER BY pg_relation_size(s.indexrelid) DESC"
            .to_string(),
        "databases" => "SELECT d.datname AS database, pg_get_userbyid(d.datdba) AS owner, \
                    pg_size_pretty(pg_database_size(d.oid)) AS size, pg_database_size(d.oid) AS size_bytes, \
                    s.numbackends AS connections, s.xact_commit AS commits, s.xact_rollback AS rollbacks, \
                    round(100.0 * s.blks_hit / NULLIF(s.blks_hit + s.blks_read, 0), 1) AS cache_hit_pct, \
                    s.deadlocks, pg_encoding_to_char(d.encoding) AS encoding \
             FROM pg_database d LEFT JOIN pg_stat_database s ON s.datid = d.oid \
             WHERE NOT d.datistemplate ORDER BY pg_database_size(d.oid) DESC"
            .to_string(),
        "roles" => "SELECT r.rolname AS role, r.rolsuper AS superuser, r.rolcanlogin AS can_login, \
                    r.rolcreatedb AS create_db, r.rolcreaterole AS create_role, r.rolreplication AS replication, \
                    r.rolbypassrls AS bypass_rls, r.rolconnlimit AS conn_limit, r.rolvaliduntil::text AS valid_until, \
                    (SELECT string_agg(g.rolname, ', ' ORDER BY g.rolname) FROM pg_auth_members m \
                     JOIN pg_roles g ON g.oid = m.roleid WHERE m.member = r.oid) AS member_of \
             FROM pg_roles r WHERE r.rolname !~ '^pg_' ORDER BY r.rolcanlogin DESC, r.rolname"
            .to_string(),
        "privileges" => "SELECT n.nspname AS schema, c.relname AS object, \
                    CASE c.relkind WHEN 'r' THEN 'table' WHEN 'p' THEN 'table' WHEN 'v' THEN 'view' \
                         WHEN 'm' THEN 'matview' WHEN 'f' THEN 'foreign table' WHEN 'S' THEN 'sequence' END AS kind, \
                    pg_get_userbyid(c.relowner) AS owner, \
                    CASE WHEN a.grantee = 0 THEN 'PUBLIC' ELSE pg_get_userbyid(a.grantee) END AS grantee, \
                    string_agg(a.privilege_type, ', ' ORDER BY a.privilege_type) AS privileges \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                  CROSS JOIN LATERAL aclexplode(c.relacl) a \
             WHERE c.relacl IS NOT NULL AND c.relkind IN ('r','p','v','m','f','S') \
               AND n.nspname NOT IN ('pg_catalog','information_schema') AND n.nspname NOT LIKE 'pg\\_toast%' \
             GROUP BY n.nspname, c.relname, c.relkind, c.relowner, a.grantee \
             ORDER BY 1, 2, 5"
            .to_string(),
        "extensions" => "SELECT e.extname AS extension, e.extversion AS installed_version, \
                    a.default_version AS available_version, \
                    CASE WHEN a.default_version IS DISTINCT FROM e.extversion THEN 'update available' ELSE '' END AS status, \
                    n.nspname AS schema, a.comment AS description \
             FROM pg_extension e JOIN pg_namespace n ON n.oid = e.extnamespace \
                  LEFT JOIN pg_available_extensions a ON a.name = e.extname \
             ORDER BY e.extname"
            .to_string(),
        "available" => "SELECT name AS extension, default_version AS version, comment AS description \
             FROM pg_available_extensions WHERE installed_version IS NULL ORDER BY name"
            .to_string(),
        _ => return None,
    };
    Some(sql)
}

/// Resultado de una vista de operaciones.
pub async fn view(session: &Session, view: &str) -> Result<ResultSet, String> {
    let sql = view_sql(view).ok_or_else(|| "La vista de operaciones no existe.".to_string())?;
    let timeout = db::effective_timeout(session, TIMEOUT_MS);
    let mut sets = db::run_simple(session, &sql, MAX_ROWS, timeout).await?;
    Ok(sets.pop().unwrap_or_default())
}

/// Cancela la consulta en curso de una sesión o la termina. En producción pide escribir el nombre de la base.
pub async fn signal(session: &Session, pid: i32, terminate: bool, confirm: &str) -> Result<(), String> {
    if session.production && confirm != session.database {
        return Err("En producción hay que escribir el nombre de la base de datos para confirmar.".to_string());
    }
    let own: i32 = session
        .client
        .query_one("SELECT pg_backend_pid()", &[])
        .await
        .map_err(err)?
        .get(0);
    if own == pid {
        return Err("No se puede cancelar ni terminar la sesión propia de Hyrax.".to_string());
    }
    let sql = if terminate { "SELECT pg_terminate_backend($1)" } else { "SELECT pg_cancel_backend($1)" };
    let done: bool = session.client.query_one(sql, &[&pid]).await.map_err(err)?.get(0);
    if !done {
        return Err("PostgreSQL no pudo enviar la señal: la sesión ya terminó o no tienes permiso.".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_view_has_sql_and_unknown_names_do_not() {
        for v in [
            "sessions", "blocking", "locks", "tables", "indexes", "databases", "roles", "privileges", "extensions",
            "available",
        ] {
            let sql = view_sql(v).unwrap_or_else(|| panic!("falta la vista {v}"));
            assert!(sql.trim_start().to_uppercase().starts_with("SELECT"), "{v}");
            assert!(!sql.contains("%s"), "{v}");
        }
        assert!(view_sql("x; DROP TABLE y").is_none());
        assert!(view_sql("").is_none());
    }
}

//! Cuánto podría escribir el usuario de la base con el que la IA lee. La IA no puede escribir en ningún caso; esto
//! avisa de que la cuenta sí podría, que es lo que conviene quitar en producción. Solo consulta el catálogo.

use serde::Serialize;

use crate::db::{err, Session};

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WriteAccess {
    pub superuser: bool,
    /// Tablas de usuario donde puede insertar, modificar, borrar o vaciar.
    pub writable_tables: i64,
    /// Schemas de usuario donde puede crear objetos.
    pub creatable_schemas: i64,
}

const SQL: &str = "SELECT r.rolsuper, \
    (SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
      WHERE c.relkind IN ('r','p') AND n.nspname <> 'information_schema' AND n.nspname !~ '^pg_' \
        AND has_schema_privilege(n.oid, 'USAGE') AND has_table_privilege(c.oid, 'INSERT, UPDATE, DELETE, TRUNCATE')), \
    (SELECT count(*) FROM pg_namespace n \
      WHERE n.nspname <> 'information_schema' AND n.nspname !~ '^pg_' AND has_schema_privilege(n.oid, 'CREATE')) \
    FROM pg_roles r WHERE r.rolname = current_user";

pub async fn write_access(session: &Session) -> Result<WriteAccess, String> {
    let row = session.client.query_one(SQL, &[]).await.map_err(err)?;
    Ok(WriteAccess { superuser: row.get(0), writable_tables: row.get(1), creatable_schemas: row.get(2) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_query_only_reads() {
        assert!(SQL.starts_with("SELECT "));
        assert!(crate::sqlscan::destructive(SQL).is_none());
    }

    /// Necesita un servidor (`HYRAX_TEST_*`); solo lee.
    #[tokio::test]
    #[ignore]
    async fn reads_the_privileges_from_a_real_server() {
        let env = |name: &str| std::env::var(name).unwrap_or_default();
        let profile: crate::models::ConnectionProfile = serde_json::from_value(serde_json::json!({
            "id": "t", "name": "t", "host": env("HYRAX_TEST_HOST"), "port": env("HYRAX_TEST_PORT").parse::<u16>().unwrap_or(5432),
            "database": env("HYRAX_TEST_DB"), "user": env("HYRAX_TEST_USER"), "password": env("HYRAX_TEST_PASSWORD"),
            "readOnly": true, "production": false
        }))
        .unwrap();
        let session = crate::db::connect(&profile).await.unwrap();
        let found = write_access(&session).await.unwrap();
        println!("{found:?}");
        assert!(found.writable_tables >= 0 && found.creatable_schemas >= 0);
    }
}

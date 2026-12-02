//! Catálogo de motores: a qué categoría pertenece cada uno y qué sabe hacer.
//!
//! Es la fuente única de las capacidades (`docs/MULTI-ENGINE.md`, decisión 7): la interfaz las pide con
//! `engine_catalog` y muestra u oculta funciones a partir de esta lista, en vez de preguntar si el motor es
//! PostgreSQL o MongoDB. Solo se añade una capacidad cuando una pantalla tiene que ocultar algo por ella.

use serde::Serialize;

use crate::models::Engine;

/// Familia de motores que comparten pantallas y contrato.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    Relational,
    Document,
    /// Claves con valores de varios tipos (Redis).
    KeyValue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    /// Consola SQL, historial, scripts y plantillas.
    Sql,
    /// Esquemas dentro de cada base (PostgreSQL); en otros motores solo hay un nivel.
    Schemas,
    /// Edición de filas por clave con control de concurrencia y cambios pendientes.
    RowEditing,
    /// Diagrama ER, revisión de diseño y comparación de esquemas y de tablas.
    SchemaTools,
    /// Pestaña de operaciones: sesiones, bloqueos y roles.
    Operations,
    /// Plan de ejecución (`EXPLAIN`).
    Explain,
    /// Índices con tamaño y uso.
    Indexes,
    /// Importar archivos en una transacción con ensayo.
    Import,
    /// Exportar resultados a archivos.
    Export,
    /// Consola de consultas estilo shell.
    Shell,
    /// El servidor ofrece un solo lectura por sesión; si falta, es solo un guardarraíl de la aplicación.
    ReadOnlySession,
    /// Cancelar una consulta en curso.
    Cancel,
    /// Túnel SSH.
    SshTunnel,
    /// Crear y eliminar bases de datos del servidor.
    DatabaseAdmin,
    /// Transacción manual en el editor SQL (confirmar o revertir).
    ManualTransaction,
    /// El editor puede preguntar al servidor si una sentencia es válida sin ejecutarla.
    SqlCheck,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EngineInfo {
    pub id: Engine,
    pub category: Category,
    pub capabilities: Vec<Capability>,
}

pub fn category(engine: Engine) -> Category {
    match engine {
        Engine::Postgres | Engine::Sqlite => Category::Relational,
        Engine::Mongodb => Category::Document,
        Engine::Redis => Category::KeyValue,
    }
}

pub fn capabilities(engine: Engine) -> Vec<Capability> {
    use Capability::*;
    match engine {
        Engine::Postgres => vec![
            Sql,
            Schemas,
            RowEditing,
            SchemaTools,
            Operations,
            Explain,
            Indexes,
            Import,
            Export,
            ReadOnlySession,
            Cancel,
            SshTunnel,
            DatabaseAdmin,
            ManualTransaction,
            SqlCheck,
        ],
        // MongoDB no tiene solo lectura por sesión ni túnel SSH todavía (etapa 14 del plan).
        Engine::Mongodb => vec![Explain, Indexes, Import, Export, Shell],
        // SQLite no tiene servidor, esquemas, operaciones ni túnel. Abre el archivo en solo lectura de verdad
        // (`ReadOnlySession`) y se interrumpe con un asa propia (`Cancel`). Las herramientas de esquema (ER,
        // revisión y comparación) y el plan de ejecución llegan cuando tengan implementación propia.
        Engine::Sqlite => vec![Sql, RowEditing, Import, Export, ReadOnlySession, Cancel],
        // Redis: navegador de claves y consola de comandos. No tiene solo lectura por sesión (la barrera real es un
        // usuario ACL con `+@read`). Admite túnel SSH (con TLS solo sin verificar: el túnel ya cifra y autentica).
        Engine::Redis => vec![Shell, SshTunnel],
    }
}

pub fn catalog() -> Vec<EngineInfo> {
    [Engine::Postgres, Engine::Mongodb, Engine::Sqlite, Engine::Redis]
        .into_iter()
        .map(|id| EngineInfo { id, category: category(id), capabilities: capabilities(id) })
        .collect()
}

/// Motores y capacidades que conoce la aplicación; no necesita conexión.
#[tauri::command]
pub fn engine_catalog() -> Vec<EngineInfo> {
    catalog()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_engine_is_in_the_catalog_once() {
        let ids: Vec<Engine> = catalog().into_iter().map(|e| e.id).collect();
        assert_eq!(ids, vec![Engine::Postgres, Engine::Mongodb, Engine::Sqlite, Engine::Redis]);
    }

    #[test]
    fn engines_belong_to_their_family() {
        assert_eq!(category(Engine::Postgres), Category::Relational);
        assert_eq!(category(Engine::Mongodb), Category::Document);
        assert_eq!(category(Engine::Sqlite), Category::Relational);
        assert_eq!(category(Engine::Redis), Category::KeyValue);
    }

    #[test]
    fn capabilities_have_no_duplicates() {
        for info in catalog() {
            let mut seen = info.capabilities.clone();
            seen.sort_by_key(|c| format!("{c:?}"));
            seen.dedup();
            assert_eq!(seen.len(), info.capabilities.len(), "{:?} repite una capacidad", info.id);
        }
    }

    #[test]
    fn only_relational_engines_offer_sql_and_row_editing() {
        let mongo = capabilities(Engine::Mongodb);
        assert!(!mongo.contains(&Capability::Sql));
        assert!(!mongo.contains(&Capability::RowEditing));
        assert!(!mongo.contains(&Capability::ReadOnlySession));
        let pg = capabilities(Engine::Postgres);
        assert!(pg.contains(&Capability::Sql) && pg.contains(&Capability::RowEditing));
    }

    #[test]
    fn the_catalog_serialises_with_names_the_interface_can_read() {
        let json = serde_json::to_value(catalog()).unwrap();
        assert_eq!(json[0]["id"], "postgres");
        assert_eq!(json[0]["category"], "relational");
        assert!(json[0]["capabilities"].as_array().unwrap().iter().any(|c| c == "read_only_session"));
        assert_eq!(json[1]["id"], "mongodb");
        assert_eq!(json[1]["category"], "document");
    }
}

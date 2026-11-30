//! Familia relacional (`docs/MULTI-ENGINE.md`, paso 3): lo que comparten los motores relacionales.
//!
//! Aquí viven el dialecto (las diferencias pequeñas de sintaxis) y el contrato `RelationalEngine`: lo que un motor
//! debe saber contestar para que las pantallas relacionales funcionen sin saber de qué motor son. Cada motor lo
//! implementa en su adaptador (`postgres.rs`); lo que solo existe en un motor se queda en el adaptador.
//! Regla del paso: **mover, no reescribir**; el contrato es la forma y SQLite (paso 4) puede cambiarla.

use std::any::Any;
use std::sync::Arc;

use async_trait::async_trait;

use crate::edit::{ApplyResult, ChangeSet};
use crate::er::ErGraph;
use crate::models::{
    ColumnFilter, ColumnInfo, CompletionTable, ExportFormat, ForeignKey, ImportResult, ObjectRef, QueryOutput, RelationInfo,
    ResultSet, SchemaInfo, SortKey, TablePage, TableStructure,
};
use crate::review::Finding;
use crate::schema_diff::Comparison;
use crate::tablecmp::TableDiff;

/// Diferencias pequeñas de sintaxis entre motores relacionales (Strategy dentro del adaptador).
pub trait Dialect: Send + Sync {
    /// Cita un identificador (tabla, columna, esquema).
    fn quote_ident(&self, name: &str) -> String;
    /// Escribe una cadena como literal SQL.
    fn quote_literal(&self, value: &str) -> String;
    /// Condición «el texto de la columna contiene el patrón», sin distinguir mayúsculas. `pattern` ya es un literal SQL
    /// y trae los comodines `%` y `_` escapados con la barra invertida.
    fn text_match(&self, column: &str, pattern: &str) -> String;
    /// El parámetro `n` (`$n` o `?n`) leído como un valor del tipo declarado de la columna; los valores viajan como texto.
    fn bind(&self, n: usize, data_type: &str) -> String;
    /// Lo mismo que `bind`, con el valor escrito en el SQL para mostrarlo en la vista previa.
    fn display_value(&self, value: Option<&str>, data_type: &str) -> String;
    /// Igualdad que trata NULL como un valor más, para comprobar que nadie cambió la fila (el parámetro es `n`).
    fn same_as(&self, column: &str, n: usize, data_type: &str) -> String;
    /// Lo mismo que `same_as`, para la vista previa.
    fn display_same_as(&self, column: &str, value: Option<&str>, data_type: &str) -> String;
}

/// PostgreSQL: identificadores con comillas dobles y literales con `E'…'` si llevan barra invertida.
pub struct PostgresDialect;

impl Dialect for PostgresDialect {
    fn quote_ident(&self, name: &str) -> String {
        format!("\"{}\"", name.replace('"', "\"\""))
    }

    fn quote_literal(&self, value: &str) -> String {
        if value.contains('\\') {
            format!("E'{}'", value.replace('\\', "\\\\").replace('\'', "''"))
        } else {
            format!("'{}'", value.replace('\'', "''"))
        }
    }

    fn text_match(&self, column: &str, pattern: &str) -> String {
        format!("{column}::text ILIKE {pattern}")
    }

    fn bind(&self, n: usize, data_type: &str) -> String {
        format!("${n}::text::{data_type}")
    }

    fn display_value(&self, value: Option<&str>, data_type: &str) -> String {
        match value {
            Some(v) => format!("{}::{data_type}", self.quote_literal(v)),
            None => format!("NULL::{data_type}"),
        }
    }

    fn same_as(&self, column: &str, n: usize, data_type: &str) -> String {
        format!("ROW({column})::text IS NOT DISTINCT FROM ROW(${n}::text::{data_type})::text")
    }

    fn display_same_as(&self, column: &str, value: Option<&str>, data_type: &str) -> String {
        format!("{column} IS NOT DISTINCT FROM {}", self.display_value(value, data_type))
    }
}

pub static POSTGRES: PostgresDialect = PostgresDialect;

/// Una tabla dentro de un esquema.
#[derive(Clone, Copy, Debug)]
pub struct TableRef<'a> {
    pub schema: &'a str,
    pub table: &'a str,
}

/// Lo que cualquier motor relacional responde sobre su catálogo: qué bases, esquemas, relaciones y columnas hay.
/// Cada método toma por dentro lo que su motor necesite para no intercalar operaciones (en PostgreSQL, el cerrojo
/// de la sesión).
#[async_trait]
pub trait RelationalEngine: Send + Sync {
    fn dialect(&self) -> &dyn Dialect;
    /// Para recuperar el tipo concreto: las comparaciones solo valen entre sesiones del mismo motor.
    fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync>;
    /// ¿Es una conexión marcada como producción? La confirmación escrita vive en la capa común, no en el motor.
    fn is_production(&self) -> bool;
    /// Nombre de la base abierta; en producción es lo que hay que escribir para confirmar.
    fn database_name(&self) -> &str;
    /// Cancela la consulta en curso de esta sesión.
    async fn cancel(&self) -> Result<(), String>;
    /// Cambia entre solo lectura y escritura según el mecanismo del motor (en PostgreSQL, la transacción de la
    /// sesión; en otros, un guardarraíl de la aplicación) y devuelve el modo que quedó. Quien llama ya validó la
    /// confirmación de producción.
    async fn set_read_only(&self, enabled: bool) -> Result<bool, String>;
    /// Bases de datos del servidor.
    async fn list_databases(&self) -> Result<Vec<String>, String>;
    /// Esquemas de la base abierta (en motores sin esquemas, uno solo).
    async fn list_schemas(&self) -> Result<Vec<SchemaInfo>, String>;
    async fn list_relations(&self, schema: &str) -> Result<Vec<RelationInfo>, String>;
    /// Columnas de una tabla o vista, con las claves que permiten editarla.
    async fn columns(&self, schema: &str, table: &str) -> Result<Vec<ColumnInfo>, String>;
    /// Tablas y columnas para el autocompletado.
    async fn completion_schema(&self) -> Result<Vec<CompletionTable>, String>;
    /// Objetos de la base para «Ir a objeto».
    async fn search_objects(&self) -> Result<Vec<ObjectRef>, String>;
    /// Estructura completa de una tabla: columnas, claves, índices, restricciones, disparadores y estadísticas.
    async fn table_structure(&self, schema: &str, table: &str) -> Result<TableStructure, String>;
    /// El DDL que recrea un objeto (tabla, vista, función, índice, tipo…); `oid` distingue funciones sobrecargadas.
    async fn object_ddl(&self, schema: &str, name: &str, kind: &str, oid: Option<u32>) -> Result<String, String>;
    /// Todas las claves foráneas de la base, para sugerir JOIN en el editor.
    async fn completion_fks(&self) -> Result<Vec<ForeignKey>, String>;
    /// Datos del diagrama ER: un esquema entero o una tabla con las que se relacionan con ella (`depth` saltos).
    async fn er_graph(&self, schema: &str, table: Option<&str>, depth: u8) -> Result<ErGraph, String>;
    /// Revisión de diseño: malas prácticas de un esquema, o de todos los de usuario con `None`.
    async fn design_review(&self, schema: Option<&str>) -> Result<Vec<Finding>, String>;

    /// Cambios que hay que aplicar al esquema de `other` para que quede como `schema` de esta sesión. Solo lee.
    /// Solo vale entre dos sesiones del mismo motor (el DDL de cada motor es distinto).
    async fn compare_schema(
        self: Arc<Self>,
        schema: &str,
        other: Arc<dyn RelationalEngine>,
        other_schema: &str,
    ) -> Result<Comparison, String>;
    /// Compara dos tablas completas emparejando las filas por `key_columns`. Solo lee, también entre dos sesiones
    /// del mismo motor.
    async fn compare_tables(
        self: Arc<Self>,
        table: TableRef<'_>,
        other: Arc<dyn RelationalEngine>,
        other_table: TableRef<'_>,
        key_columns: &[String],
        max_rows: usize,
    ) -> Result<TableDiff, String>;

    /// Una página de una tabla, con filtros y orden; incluye la estimación de filas si no hay filtros.
    async fn table_page(
        &self,
        schema: &str,
        table: &str,
        limit: u32,
        offset: u64,
        filters: &[ColumnFilter],
        order: &[SortKey],
    ) -> Result<TablePage, String>;
    /// Cuenta las filas que cumplen los filtros (puede tardar: tiene su propio límite de tiempo).
    async fn count_rows(&self, schema: &str, table: &str, filters: &[ColumnFilter]) -> Result<i64, String>;
    /// Ejecuta una o varias sentencias. `timeout_ms` es lo pedido; el motor lo ajusta a sus reglas (producción).
    async fn run_sql(&self, sql: &str, limit: usize, timeout_ms: u64) -> Result<QueryOutput, String>;
    /// Ensayo: ejecuta dentro de una transacción y la revierte, sin guardar nada.
    async fn run_sql_dry(&self, sql: &str, limit: usize, timeout_ms: u64) -> Result<QueryOutput, String>;

    /// Escribe una tabla (con filtros y orden) en un archivo, en streaming; devuelve las filas escritas.
    async fn export_table(
        &self,
        schema: &str,
        table: &str,
        filters: &[ColumnFilter],
        order: &[SortKey],
        format: ExportFormat,
        path: &str,
    ) -> Result<u64, String>;
    /// Escribe el resultado de una consulta en un archivo, en streaming; devuelve las filas escritas.
    async fn export_sql(&self, sql: &str, format: ExportFormat, path: &str) -> Result<u64, String>;

    /// El SQL que se ejecutaría al aplicar los cambios, para revisarlo antes.
    async fn preview_changes(&self, schema: &str, table: &str, changes: &ChangeSet) -> Result<Vec<String>, String>;
    /// Aplica los cambios de filas en una sola transacción, con control de concurrencia por fila.
    async fn apply_changes(&self, schema: &str, table: &str, changes: &ChangeSet) -> Result<ApplyResult, String>;

    /// Inserta filas importadas en una sola transacción; con `dry_run` la revierte al final.
    async fn import_rows(
        &self,
        schema: &str,
        table: &str,
        columns: &[String],
        rows: &[Vec<Option<String>>],
        dry_run: bool,
    ) -> Result<ImportResult, String>;
    /// Elimina una tabla, vista u otro objeto; exige el nombre escrito como confirmación y devuelve el SQL ejecutado.
    async fn drop_object(
        &self,
        schema: &str,
        name: &str,
        kind: &str,
        cascade: bool,
        confirm: &str,
    ) -> Result<String, String>;
}

/// Capacidad `operations`: monitor del servidor (sesiones, bloqueos, estadísticas, roles). Es un trait aparte porque
/// no todos los motores relacionales lo tienen (SQLite no tiene servidor): un motor sin esta capacidad no lo implementa
/// en vez de devolver «no soportado» desde `RelationalEngine`.
#[async_trait]
pub trait Operations: Send + Sync {
    /// Una vista fija de solo lectura (`sessions`, `blocking`, `locks`, `tables`, `indexes`, `databases`, `roles`…).
    async fn ops_view(&self, view: &str) -> Result<ResultSet, String>;
    /// Cancela la consulta de una sesión del servidor o la termina; en producción pide el nombre de la base.
    async fn ops_signal(&self, pid: i32, terminate: bool, confirm: &str) -> Result<(), String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn postgres_quotes_identifiers_doubling_the_quotes() {
        assert_eq!(POSTGRES.quote_ident("orders"), "\"orders\"");
        assert_eq!(POSTGRES.quote_ident("we\"ird"), "\"we\"\"ird\"");
        assert_eq!(POSTGRES.quote_ident("a b;drop"), "\"a b;drop\"");
    }

    #[test]
    fn postgres_literals_escape_quotes_and_use_the_e_form_with_backslashes() {
        assert_eq!(POSTGRES.quote_literal("it's"), "'it''s'");
        assert_eq!(POSTGRES.quote_literal("a\\b"), "E'a\\\\b'");
        assert_eq!(POSTGRES.quote_literal("a\\'b"), "E'a\\\\''b'");
    }
}

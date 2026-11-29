//! Adaptador de PostgreSQL de la familia relacional: implementa `RelationalEngine` sobre la sesión de una base.
//!
//! Los métodos solo toman el cerrojo de la sesión y llaman al código que ya existía (`db`, `schema`, `edit`);
//! no reescriben nada (paso 3 de `docs/MULTI-ENGINE.md`).

use std::any::Any;
use std::sync::Arc;

use async_trait::async_trait;

use crate::db::{self, Session};
use crate::edit::{ApplyResult, ChangeSet};
use crate::er::ErGraph;
use crate::models::{
    ColumnFilter, ColumnInfo, CompletionTable, ExportFormat, ForeignKey, ImportResult, ObjectRef, QueryOutput, RelationInfo,
    ResultSet, SchemaInfo, SortKey, TablePage, TableStructure,
};
use crate::review::Finding;
use crate::schema_diff::Comparison;
use crate::tablecmp::{self, TableDiff};
use crate::relational::{Dialect, Operations, RelationalEngine, TableRef, POSTGRES};
use crate::{dropping, edit, er, export, import, ops, review, schema, schema_diff};

#[async_trait]
impl Operations for Session {
    async fn ops_view(&self, view: &str) -> Result<ResultSet, String> {
        let _gate = self.gate.read().await;
        ops::view(self, view).await
    }

    async fn ops_signal(&self, pid: i32, terminate: bool, confirm: &str) -> Result<(), String> {
        let _gate = self.gate.read().await;
        ops::signal(self, pid, terminate, confirm).await
    }
}

/// La otra sesión de una comparación, si es de PostgreSQL.
fn same_engine(other: Arc<dyn RelationalEngine>) -> Result<Arc<Session>, String> {
    other
        .into_any()
        .downcast::<Session>()
        .map_err(|_| "Solo se puede comparar entre conexiones del mismo motor.".to_string())
}

#[async_trait]
impl RelationalEngine for Session {
    fn dialect(&self) -> &dyn Dialect {
        &POSTGRES
    }

    fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync> {
        self
    }

    fn is_production(&self) -> bool {
        self.production
    }

    fn database_name(&self) -> &str {
        &self.database
    }

    async fn cancel(&self) -> Result<(), String> {
        db::cancel(self).await
    }

    async fn set_read_only(&self, enabled: bool) -> Result<bool, String> {
        db::apply_mode(self, enabled).await
    }

    async fn list_databases(&self) -> Result<Vec<String>, String> {
        let _gate = self.gate.read().await;
        db::list_databases(&self.client).await
    }

    async fn list_schemas(&self) -> Result<Vec<SchemaInfo>, String> {
        let _gate = self.gate.read().await;
        db::list_schemas(&self.client).await
    }

    async fn list_relations(&self, schema: &str) -> Result<Vec<RelationInfo>, String> {
        let _gate = self.gate.read().await;
        db::list_relations(&self.client, schema).await
    }

    async fn columns(&self, schema: &str, table: &str) -> Result<Vec<ColumnInfo>, String> {
        let _gate = self.gate.read().await;
        edit::columns_with_view_keys(&self.client, schema, table).await
    }

    async fn completion_schema(&self) -> Result<Vec<CompletionTable>, String> {
        let _gate = self.gate.read().await;
        db::completion_schema(&self.client).await
    }

    async fn search_objects(&self) -> Result<Vec<ObjectRef>, String> {
        let _gate = self.gate.read().await;
        schema::search_objects(&self.client).await
    }

    async fn table_structure(&self, schema: &str, table: &str) -> Result<TableStructure, String> {
        let _gate = self.gate.read().await;
        schema::table_structure(&self.client, schema, table).await
    }

    async fn object_ddl(&self, schema: &str, name: &str, kind: &str, oid: Option<u32>) -> Result<String, String> {
        let _gate = self.gate.read().await;
        schema::object_ddl(&self.client, schema, name, kind, oid).await
    }

    async fn completion_fks(&self) -> Result<Vec<ForeignKey>, String> {
        let _gate = self.gate.read().await;
        schema::completion_fks(&self.client).await
    }

    async fn er_graph(&self, schema: &str, table: Option<&str>, depth: u8) -> Result<ErGraph, String> {
        let _gate = self.gate.read().await;
        er::graph(&self.client, schema, table, depth).await
    }

    async fn design_review(&self, schema: Option<&str>) -> Result<Vec<Finding>, String> {
        let _gate = self.gate.read().await;
        review::review(&self.client, schema).await
    }

    async fn compare_schema(
        self: Arc<Self>,
        schema: &str,
        other: Arc<dyn RelationalEngine>,
        other_schema: &str,
    ) -> Result<Comparison, String> {
        let target = same_engine(other)?;
        if Arc::ptr_eq(&self, &target) {
            let _gate = self.gate.read().await;
            return schema_diff::compare(&self.client, schema, &self.client, other_schema, true).await;
        }
        let _g1 = self.gate.read().await;
        let _g2 = target.gate.read().await;
        schema_diff::compare(&self.client, schema, &target.client, other_schema, false).await
    }

    async fn compare_tables(
        self: Arc<Self>,
        table: TableRef<'_>,
        other: Arc<dyn RelationalEngine>,
        other_table: TableRef<'_>,
        key_columns: &[String],
        max_rows: usize,
    ) -> Result<TableDiff, String> {
        let b = same_engine(other)?;
        // las puertas se toman siempre en el mismo orden para que dos comparaciones a la vez no se bloqueen entre sí
        let same = Arc::ptr_eq(&self, &b);
        let (first, second) = if Arc::as_ptr(&self) <= Arc::as_ptr(&b) { (&self, &b) } else { (&b, &self) };
        let _g1 = first.gate.write().await;
        let _g2 = if same { None } else { Some(second.gate.write().await) };
        tablecmp::compare(
            tablecmp::Target { session: &self, schema: table.schema, table: table.table },
            tablecmp::Target { session: &b, schema: other_table.schema, table: other_table.table },
            key_columns,
            max_rows,
        )
        .await
    }

    async fn table_page(
        &self,
        schema: &str,
        table: &str,
        limit: u32,
        offset: u64,
        filters: &[ColumnFilter],
        order: &[SortKey],
    ) -> Result<TablePage, String> {
        let _gate = self.gate.read().await;
        db::table_page(self, schema, table, limit, offset, filters, order).await
    }

    async fn count_rows(&self, schema: &str, table: &str, filters: &[ColumnFilter]) -> Result<i64, String> {
        let _gate = self.gate.read().await;
        db::count_rows(self, schema, table, filters).await
    }

    async fn run_sql(&self, sql: &str, limit: usize, timeout_ms: u64) -> Result<QueryOutput, String> {
        let _gate = self.gate.read().await;
        let timeout_ms = db::effective_timeout(self, timeout_ms);
        db::run_sql(self, sql, limit, timeout_ms).await
    }

    async fn run_sql_dry(&self, sql: &str, limit: usize, timeout_ms: u64) -> Result<QueryOutput, String> {
        // El ensayo abre una transacción: nada más puede intercalarse, por eso toma el cerrojo de escritura.
        let _gate = self.gate.write().await;
        let timeout_ms = db::effective_timeout(self, timeout_ms);
        db::run_sql_dry(self, sql, limit, timeout_ms).await
    }

    async fn export_table(
        &self,
        schema: &str,
        table: &str,
        filters: &[ColumnFilter],
        order: &[SortKey],
        format: ExportFormat,
        path: &str,
    ) -> Result<u64, String> {
        let _gate = self.gate.read().await;
        let sql = db::table_select_sql(schema, table, filters, order, None)?;
        let dialect = self.dialect();
        let label = format!("{}.{}", dialect.quote_ident(schema), dialect.quote_ident(table));
        export::export_query(self, &sql, format, path, &label).await
    }

    async fn export_sql(&self, sql: &str, format: ExportFormat, path: &str) -> Result<u64, String> {
        let _gate = self.gate.read().await;
        let statement = sql.trim().trim_end_matches(';').trim();
        export::export_query(self, statement, format, path, &self.dialect().quote_ident("resultado")).await
    }

    async fn preview_changes(&self, schema: &str, table: &str, changes: &ChangeSet) -> Result<Vec<String>, String> {
        let _gate = self.gate.read().await;
        edit::preview_changes(self, schema, table, changes).await
    }

    async fn apply_changes(&self, schema: &str, table: &str, changes: &ChangeSet) -> Result<ApplyResult, String> {
        let _gate = self.gate.write().await;
        edit::apply_changes(self, schema, table, changes).await
    }

    async fn import_rows(
        &self,
        schema: &str,
        table: &str,
        columns: &[String],
        rows: &[Vec<Option<String>>],
        dry_run: bool,
    ) -> Result<ImportResult, String> {
        let _gate = self.gate.write().await;
        import::import_rows(self, schema, table, columns, rows, dry_run).await
    }

    async fn drop_object(
        &self,
        schema: &str,
        name: &str,
        kind: &str,
        cascade: bool,
        confirm: &str,
    ) -> Result<String, String> {
        let _gate = self.gate.write().await;
        dropping::drop_object(self, schema, name, kind, cascade, confirm).await
    }
}

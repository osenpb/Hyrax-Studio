//! Adaptador de PostgreSQL de la familia relacional: implementa `RelationalEngine` sobre la sesión de una base.
//!
//! Los métodos solo toman el cerrojo de la sesión y llaman al código que ya existía (`db`, `schema`, `edit`);
//! no reescriben nada (paso 3 de `docs/MULTI-ENGINE.md`).

use async_trait::async_trait;

use crate::db::{self, Session};
use crate::models::{ColumnInfo, CompletionTable, ObjectRef, RelationInfo, SchemaInfo};
use crate::relational::{Dialect, RelationalEngine, POSTGRES};
use crate::{edit, schema};

#[async_trait]
impl RelationalEngine for Session {
    fn dialect(&self) -> &dyn Dialect {
        &POSTGRES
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
}

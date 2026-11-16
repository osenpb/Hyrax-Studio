//! Datos para el diagrama entidad-relación: las tablas de un esquema (o una tabla y las que se relacionan con ella)
//! con sus columnas, y las claves foráneas entre ellas. Solo lee el catálogo.

use std::collections::BTreeSet;

use serde::Serialize;
use tokio_postgres::Client;

use crate::db::err;

/// Tablas máximas en un diagrama (más no se pueden leer ni dibujar).
pub const MAX_TABLES: usize = 150;
/// Saltos máximos desde la tabla de partida.
pub const MAX_DEPTH: u8 = 3;

#[derive(Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ErColumn {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub primary_key: bool,
    pub foreign_key: bool,
}

#[derive(Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ErTable {
    pub schema: String,
    pub name: String,
    pub estimated_rows: Option<i64>,
    pub columns: Vec<ErColumn>,
}

#[derive(Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ErRelation {
    pub name: String,
    pub from_schema: String,
    pub from_table: String,
    pub from_columns: Vec<String>,
    pub to_schema: String,
    pub to_table: String,
    pub to_columns: Vec<String>,
    pub on_delete: String,
    pub on_update: String,
    /// Las columnas de origen admiten NULL: la relación es opcional.
    pub optional: bool,
    /// Las columnas de origen son únicas: la relación es uno a uno.
    pub one_to_one: bool,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ErGraph {
    pub tables: Vec<ErTable>,
    pub relations: Vec<ErRelation>,
    /// Había más tablas que el máximo y se dejaron fuera.
    pub truncated: bool,
}

const RELATIONS_SQL: &str = "\
SELECT con.conname::text, fn.nspname::text, fc.relname::text, \
       ARRAY(SELECT a.attname::text FROM unnest(con.conkey) WITH ORDINALITY k(n, o) \
             JOIN pg_attribute a ON a.attrelid = con.conrelid AND a.attnum = k.n ORDER BY k.o), \
       tn.nspname::text, tc.relname::text, \
       ARRAY(SELECT a.attname::text FROM unnest(con.confkey) WITH ORDINALITY k(n, o) \
             JOIN pg_attribute a ON a.attrelid = con.confrelid AND a.attnum = k.n ORDER BY k.o), \
       con.confdeltype::text, con.confupdtype::text, \
       EXISTS (SELECT 1 FROM pg_attribute a WHERE a.attrelid = con.conrelid AND a.attnum = ANY(con.conkey) \
               AND NOT a.attnotnull), \
       EXISTS (SELECT 1 FROM pg_index i WHERE i.indrelid = con.conrelid AND i.indisunique AND i.indpred IS NULL \
               AND i.indnkeyatts = cardinality(con.conkey) \
               AND (i.indkey::int2[])[0:i.indnkeyatts - 1] @> con.conkey) \
FROM pg_constraint con \
JOIN pg_class fc ON fc.oid = con.conrelid JOIN pg_namespace fn ON fn.oid = fc.relnamespace \
JOIN pg_class tc ON tc.oid = con.confrelid JOIN pg_namespace tn ON tn.oid = tc.relnamespace \
WHERE con.contype = 'f' AND con.conparentid = 0 AND con.conrelid = ANY($1::oid[]) AND con.confrelid = ANY($1::oid[]) \
ORDER BY fn.nspname, fc.relname, con.conname";

fn action(code: &str) -> String {
    crate::schema::fk_action(code).to_string()
}

/// Identificadores de las tablas relacionadas por clave foránea con `seed`, hasta `depth` saltos.
async fn neighbours(client: &Client, seed: u32, depth: u8) -> Result<Vec<u32>, String> {
    let mut seen: BTreeSet<u32> = BTreeSet::from([seed]);
    let mut frontier: Vec<u32> = vec![seed];
    for _ in 0..depth.min(MAX_DEPTH) {
        if frontier.is_empty() || seen.len() >= MAX_TABLES {
            break;
        }
        let rows = client
            .query(
                "SELECT conrelid, confrelid FROM pg_constraint \
                 WHERE contype = 'f' AND conparentid = 0 AND (conrelid = ANY($1::oid[]) OR confrelid = ANY($1::oid[]))",
                &[&frontier],
            )
            .await
            .map_err(err)?;
        let mut next = Vec::new();
        for r in &rows {
            let (a, b): (u32, u32) = (r.get(0), r.get(1));
            for id in [a, b] {
                if seen.len() < MAX_TABLES && seen.insert(id) {
                    next.push(id);
                }
            }
        }
        frontier = next;
    }
    Ok(seen.into_iter().collect())
}

/// Tablas ordinarias y particionadas (sin las particiones hijas) de un esquema.
async fn schema_tables(client: &Client, schema: &str) -> Result<(Vec<u32>, bool), String> {
    let rows = client
        .query(
            "SELECT c.oid FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relkind IN ('r','p') AND NOT c.relispartition \
             ORDER BY c.relname LIMIT $2",
            &[&schema, &((MAX_TABLES + 1) as i64)],
        )
        .await
        .map_err(err)?;
    let mut ids: Vec<u32> = rows.iter().map(|r| r.get(0)).collect();
    let truncated = ids.len() > MAX_TABLES;
    ids.truncate(MAX_TABLES);
    Ok((ids, truncated))
}

async fn table_oid(client: &Client, schema: &str, table: &str) -> Result<u32, String> {
    let row = client
        .query_opt(
            "SELECT c.oid FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relname = $2 AND c.relkind IN ('r','p')",
            &[&schema, &table],
        )
        .await
        .map_err(err)?;
    row.map(|r| r.get(0)).ok_or_else(|| "La tabla no existe o no es una tabla.".to_string())
}

/// Grafo de un esquema entero (`table = None`) o de una tabla y sus vecinas hasta `depth` saltos.
pub async fn graph(client: &Client, schema: &str, table: Option<&str>, depth: u8) -> Result<ErGraph, String> {
    let (ids, truncated) = match table {
        Some(t) => {
            let seed = table_oid(client, schema, t).await?;
            let ids = neighbours(client, seed, depth).await?;
            let capped = ids.len() >= MAX_TABLES;
            (ids, capped)
        }
        None => schema_tables(client, schema).await?,
    };
    if ids.is_empty() {
        return Ok(ErGraph { tables: vec![], relations: vec![], truncated: false });
    }

    let table_rows = client
        .query(
            "SELECT c.oid, n.nspname::text, c.relname::text, NULLIF(c.reltuples, -1)::bigint \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE c.oid = ANY($1::oid[]) ORDER BY n.nspname, c.relname",
            &[&ids],
        )
        .await
        .map_err(err)?;
    let column_rows = client
        .query(
            "SELECT a.attrelid, a.attname::text, format_type(a.atttypid, a.atttypmod), NOT a.attnotnull, \
                    EXISTS (SELECT 1 FROM pg_constraint p WHERE p.conrelid = a.attrelid AND p.contype = 'p' \
                            AND a.attnum = ANY(p.conkey)), \
                    EXISTS (SELECT 1 FROM pg_constraint f WHERE f.conrelid = a.attrelid AND f.contype = 'f' \
                            AND a.attnum = ANY(f.conkey)) \
             FROM pg_attribute a WHERE a.attrelid = ANY($1::oid[]) AND a.attnum > 0 AND NOT a.attisdropped \
             ORDER BY a.attrelid, a.attnum",
            &[&ids],
        )
        .await
        .map_err(err)?;

    let mut tables: Vec<(u32, ErTable)> = table_rows
        .iter()
        .map(|r| {
            (
                r.get::<_, u32>(0),
                ErTable { schema: r.get(1), name: r.get(2), estimated_rows: r.get(3), columns: Vec::new() },
            )
        })
        .collect();
    for r in &column_rows {
        let oid: u32 = r.get(0);
        if let Some((_, t)) = tables.iter_mut().find(|(id, _)| *id == oid) {
            t.columns.push(ErColumn {
                name: r.get(1),
                data_type: r.get(2),
                nullable: r.get(3),
                primary_key: r.get(4),
                foreign_key: r.get(5),
            });
        }
    }

    let relation_rows = client.query(RELATIONS_SQL, &[&ids]).await.map_err(err)?;
    let relations = relation_rows
        .iter()
        .map(|r| ErRelation {
            name: r.get(0),
            from_schema: r.get(1),
            from_table: r.get(2),
            from_columns: r.get(3),
            to_schema: r.get(4),
            to_table: r.get(5),
            to_columns: r.get(6),
            on_delete: action(&r.get::<_, String>(7)),
            on_update: action(&r.get::<_, String>(8)),
            optional: r.get(9),
            one_to_one: r.get(10),
        })
        .collect();

    Ok(ErGraph { tables: tables.into_iter().map(|(_, t)| t).collect(), relations, truncated })
}

// Comparación completa de dos tablas, sin tope de filas. Las dos se leen ordenadas por la clave con cursores y se van
// fusionando fila a fila, así que solo hay en memoria un lote de cada lado, no las tablas enteras. Los valores se
// comparan como texto; la clave se ordena por su texto con la colación «C» (orden por bytes), que es igual en todos
// los servidores y es el mismo orden con el que se fusiona aquí.

use std::cmp::Ordering;
use std::collections::VecDeque;
use std::sync::Arc;

use serde::Serialize;
use tokio_postgres::SimpleQueryMessage;

use crate::db::{self, Session};

pub type Cell = Option<String>;
pub type Row = Vec<Cell>;

const BATCH: usize = 2000;
pub const MIN_SHOWN: usize = 100;
pub const MAX_SHOWN: usize = 20_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DiffKind {
    Added,
    Removed,
    Changed,
}

#[derive(Debug, Serialize)]
pub struct DiffRow {
    pub kind: DiffKind,
    pub a: Option<Row>,
    pub b: Option<Row>,
    pub changed: Vec<usize>,
}

#[derive(Debug, Default, Serialize)]
pub struct Counts {
    pub added: u64,
    pub removed: u64,
    pub changed: u64,
    pub same: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableDiff {
    pub columns: Vec<String>,
    /// Solo las filas que difieren, hasta el máximo pedido (las iguales solo se cuentan).
    pub rows: Vec<DiffRow>,
    pub counts: Counts,
    pub only_in_a: Vec<String>,
    pub only_in_b: Vec<String>,
    pub duplicate_keys: u64,
    /// Hay más diferencias de las que se devuelven.
    pub truncated: bool,
    pub scanned_a: u64,
    pub scanned_b: u64,
}

/// Origen de filas ya ordenadas por la clave.
pub trait RowSource {
    async fn next(&mut self) -> Result<Option<Row>, String>;
}

fn key_of<'a>(row: &'a Row, keys: &[usize]) -> Result<Vec<&'a str>, String> {
    keys.iter()
        .map(|&i| {
            row.get(i)
                .and_then(|c| c.as_deref())
                .ok_or_else(|| "Una columna clave tiene valores NULL: no sirve para emparejar filas.".to_string())
        })
        .collect()
}

fn compare_keys(a: &[&str], b: &[&str]) -> Ordering {
    for (x, y) in a.iter().zip(b) {
        match x.as_bytes().cmp(y.as_bytes()) {
            Ordering::Equal => {}
            other => return other,
        }
    }
    Ordering::Equal
}

/// Lado de la fusión: guarda la fila actual y salta las repetidas (misma clave que la anterior).
struct Side<S: RowSource> {
    source: S,
    current: Option<Row>,
    scanned: u64,
    duplicates: u64,
}

impl<S: RowSource> Side<S> {
    async fn advance(&mut self, keys: &[usize]) -> Result<(), String> {
        let previous = self.current.take();
        loop {
            let Some(row) = self.source.next().await? else {
                self.current = None;
                return Ok(());
            };
            self.scanned += 1;
            if let Some(prev) = &previous {
                match compare_keys(&key_of(prev, keys)?, &key_of(&row, keys)?) {
                    Ordering::Equal => {
                        self.duplicates += 1;
                        continue;
                    }
                    Ordering::Greater => {
                        return Err("Las filas no llegaron ordenadas por la clave; no se puede comparar.".to_string())
                    }
                    Ordering::Less => {}
                }
            }
            self.current = Some(row);
            return Ok(());
        }
    }
}

/// Fusiona dos orígenes ordenados por `keys` (posiciones de las columnas clave).
pub async fn merge_compare<A: RowSource, B: RowSource>(
    a: A,
    b: B,
    keys: &[usize],
    columns: Vec<String>,
    max_rows: usize,
) -> Result<TableDiff, String> {
    let mut a = Side { source: a, current: None, scanned: 0, duplicates: 0 };
    let mut b = Side { source: b, current: None, scanned: 0, duplicates: 0 };
    a.advance(keys).await?;
    b.advance(keys).await?;

    let mut counts = Counts::default();
    let mut rows = Vec::new();
    let mut truncated = false;
    let keep = |row: DiffRow, rows: &mut Vec<DiffRow>, truncated: &mut bool| {
        if rows.len() < max_rows {
            rows.push(row);
        } else {
            *truncated = true;
        }
    };

    loop {
        let order = match (&a.current, &b.current) {
            (None, None) => break,
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (Some(x), Some(y)) => compare_keys(&key_of(x, keys)?, &key_of(y, keys)?),
        };
        match order {
            Ordering::Less => {
                counts.removed += 1;
                let row = a.current.clone();
                keep(DiffRow { kind: DiffKind::Removed, a: row, b: None, changed: vec![] }, &mut rows, &mut truncated);
                a.advance(keys).await?;
            }
            Ordering::Greater => {
                counts.added += 1;
                let row = b.current.clone();
                keep(DiffRow { kind: DiffKind::Added, a: None, b: row, changed: vec![] }, &mut rows, &mut truncated);
                b.advance(keys).await?;
            }
            Ordering::Equal => {
                let (x, y) = (a.current.as_ref().unwrap(), b.current.as_ref().unwrap());
                let changed: Vec<usize> = (0..x.len()).filter(|&i| x.get(i) != y.get(i)).collect();
                if changed.is_empty() {
                    counts.same += 1;
                } else {
                    counts.changed += 1;
                    let row = DiffRow { kind: DiffKind::Changed, a: Some(x.clone()), b: Some(y.clone()), changed };
                    keep(row, &mut rows, &mut truncated);
                }
                a.advance(keys).await?;
                b.advance(keys).await?;
            }
        }
    }

    Ok(TableDiff {
        columns,
        rows,
        counts,
        only_in_a: vec![],
        only_in_b: vec![],
        duplicate_keys: a.duplicates + b.duplicates,
        truncated,
        scanned_a: a.scanned,
        scanned_b: b.scanned,
    })
}

/// Cursor de PostgreSQL leído por lotes (`FETCH`) dentro de una transacción de solo lectura ya abierta.
pub struct PgCursor {
    session: Arc<Session>,
    name: String,
    columns: usize,
    buffer: VecDeque<Row>,
    done: bool,
}

impl RowSource for PgCursor {
    async fn next(&mut self) -> Result<Option<Row>, String> {
        if self.buffer.is_empty() && !self.done {
            let messages = self
                .session
                .client
                .simple_query(&format!("FETCH {BATCH} FROM {}", self.name))
                .await
                .map_err(db::err)?;
            let mut got = 0;
            for message in messages {
                if let SimpleQueryMessage::Row(row) = message {
                    got += 1;
                    self.buffer.push_back((0..self.columns).map(|i| row.get(i).map(String::from)).collect());
                }
            }
            if got < BATCH {
                self.done = true;
            }
        }
        Ok(self.buffer.pop_front())
    }
}

/// Columnas de la tabla (o vista), en orden.
async fn columns_of(session: &Session, schema: &str, table: &str) -> Result<Vec<String>, String> {
    let rows = session
        .client
        .query(
            "SELECT column_name::text FROM information_schema.columns \
             WHERE table_schema = $1 AND table_name = $2 ORDER BY ordinal_position",
            &[&schema, &table],
        )
        .await
        .map_err(db::err)?;
    if rows.is_empty() {
        return Err(format!("La tabla {schema}.{table} no existe o no tiene columnas visibles."));
    }
    Ok(rows.iter().map(|r| r.get::<_, String>(0)).collect())
}

/// SELECT de las columnas comunes, ordenado por el texto de la clave con la colación «C».
pub fn select_sql(schema: &str, table: &str, columns: &[String], keys: &[String]) -> String {
    let cols = columns.iter().map(|c| db::quote_ident(c)).collect::<Vec<_>>().join(", ");
    let order = keys
        .iter()
        .map(|k| format!("({}::text) COLLATE \"C\"", db::quote_ident(k)))
        .collect::<Vec<_>>()
        .join(", ");
    format!("SELECT {cols} FROM {}.{} ORDER BY {order}", db::quote_ident(schema), db::quote_ident(table))
}

pub struct Target<'a> {
    pub session: &'a Arc<Session>,
    pub schema: &'a str,
    pub table: &'a str,
}

/// Compara dos tablas completas. El llamador debe tener tomada la puerta (`gate`) de las sesiones implicadas.
pub async fn compare(a: Target<'_>, b: Target<'_>, key_columns: &[String], max_rows: usize) -> Result<TableDiff, String> {
    let max_rows = max_rows.clamp(MIN_SHOWN, MAX_SHOWN);
    let cols_a = columns_of(a.session, a.schema, a.table).await?;
    let cols_b = columns_of(b.session, b.schema, b.table).await?;
    let common: Vec<String> = cols_a.iter().filter(|c| cols_b.contains(c)).cloned().collect();
    let only_a: Vec<String> = cols_a.iter().filter(|c| !cols_b.contains(c)).cloned().collect();
    let only_b: Vec<String> = cols_b.iter().filter(|c| !cols_a.contains(c)).cloned().collect();
    if key_columns.is_empty() {
        return Err("Elige al menos una columna clave para emparejar las filas.".to_string());
    }
    let mut positions = Vec::new();
    for k in key_columns {
        let Some(i) = common.iter().position(|c| c == k) else {
            return Err(format!("La columna clave «{k}» no existe en las dos tablas."));
        };
        positions.push(i);
    }

    let same_session = Arc::ptr_eq(a.session, b.session);
    let timeout = db::effective_timeout(a.session, 0).max(db::effective_timeout(b.session, 0));
    let setup = format!("BEGIN READ ONLY; SET LOCAL statement_timeout = {timeout}");
    let result = async {
        a.session.client.batch_execute(&setup).await.map_err(db::err)?;
        if !same_session {
            b.session.client.batch_execute(&setup).await.map_err(db::err)?;
        }
        let declare = |s: &Target<'_>, name: &str| {
            format!("DECLARE {name} CURSOR FOR {}", select_sql(s.schema, s.table, &common, key_columns))
        };
        a.session.client.batch_execute(&declare(&a, "hyrax_cmp_a")).await.map_err(db::err)?;
        b.session.client.batch_execute(&declare(&b, "hyrax_cmp_b")).await.map_err(db::err)?;
        let cursor = |session: &Arc<Session>, name: &str| PgCursor {
            session: session.clone(),
            name: name.to_string(),
            columns: common.len(),
            buffer: VecDeque::new(),
            done: false,
        };
        merge_compare(cursor(a.session, "hyrax_cmp_a"), cursor(b.session, "hyrax_cmp_b"), &positions, common.clone(), max_rows).await
    }
    .await;
    // la transacción solo leyó: se descarta siempre, también si algo falló
    let _ = a.session.client.batch_execute("ROLLBACK").await;
    if !same_session {
        let _ = b.session.client.batch_execute("ROLLBACK").await;
    }
    let mut diff = result?;
    diff.only_in_a = only_a;
    diff.only_in_b = only_b;
    Ok(diff)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Mem(VecDeque<Row>);
    impl RowSource for Mem {
        async fn next(&mut self) -> Result<Option<Row>, String> {
            Ok(self.0.pop_front())
        }
    }
    fn mem(rows: &[&[Option<&str>]]) -> Mem {
        Mem(rows.iter().map(|r| r.iter().map(|c| c.map(String::from)).collect()).collect())
    }
    fn cols() -> Vec<String> {
        vec!["id".into(), "v".into()]
    }

    #[tokio::test]
    async fn merges_added_removed_changed_and_same() {
        let a = mem(&[&[Some("1"), Some("a")], &[Some("2"), Some("b")], &[Some("4"), Some("d")]]);
        let b = mem(&[&[Some("2"), Some("B")], &[Some("3"), Some("c")], &[Some("4"), Some("d")]]);
        let d = merge_compare(a, b, &[0], cols(), 100).await.unwrap();
        assert_eq!((d.counts.removed, d.counts.added, d.counts.changed, d.counts.same), (1, 1, 1, 1));
        assert_eq!(d.rows.len(), 3);
        assert_eq!(d.rows[0].kind, DiffKind::Removed);
        assert_eq!(d.rows[1].kind, DiffKind::Changed);
        assert_eq!(d.rows[1].changed, vec![1]);
        assert_eq!(d.rows[2].kind, DiffKind::Added);
        assert!(!d.truncated);
        assert_eq!((d.scanned_a, d.scanned_b), (3, 3));
    }

    #[tokio::test]
    async fn orders_keys_as_bytes_not_as_numbers() {
        // el servidor ordena el texto de la clave con COLLATE "C": «10» va antes que «9»
        let a = mem(&[&[Some("10"), Some("x")], &[Some("9"), Some("y")]]);
        let b = mem(&[&[Some("10"), Some("x")], &[Some("9"), Some("y")]]);
        let d = merge_compare(a, b, &[0], cols(), 100).await.unwrap();
        assert_eq!(d.counts.same, 2);
    }

    #[tokio::test]
    async fn counts_everything_but_returns_only_the_requested_rows() {
        let rows: Vec<Vec<Option<String>>> = (0..500).map(|i| vec![Some(format!("{i:04}")), Some("a".into())]).collect();
        let a = Mem(rows.iter().cloned().collect());
        let b = Mem(VecDeque::new());
        let d = merge_compare(a, b, &[0], cols(), 120).await.unwrap();
        assert_eq!(d.counts.removed, 500);
        assert_eq!(d.rows.len(), 120);
        assert!(d.truncated);
    }

    #[tokio::test]
    async fn repeated_keys_are_counted_and_only_the_first_is_compared() {
        let a = mem(&[&[Some("1"), Some("a")], &[Some("1"), Some("z")], &[Some("2"), Some("b")]]);
        let b = mem(&[&[Some("1"), Some("a")], &[Some("2"), Some("b")], &[Some("2"), Some("q")]]);
        let d = merge_compare(a, b, &[0], cols(), 100).await.unwrap();
        assert_eq!(d.duplicate_keys, 2);
        assert_eq!(d.counts.same, 2);
    }

    #[tokio::test]
    async fn null_keys_and_unsorted_input_are_errors() {
        let a = mem(&[&[None, Some("a")]]);
        let b = mem(&[&[Some("1"), Some("a")]]);
        assert!(merge_compare(a, b, &[0], cols(), 100).await.unwrap_err().contains("NULL"));
        let a = mem(&[&[Some("2"), Some("a")], &[Some("1"), Some("a")]]);
        let b = mem(&[]);
        assert!(merge_compare(a, b, &[0], cols(), 100).await.unwrap_err().contains("ordenadas"));
    }

    #[tokio::test]
    async fn composite_keys_compare_column_by_column() {
        let a = mem(&[&[Some("1"), Some("a")], &[Some("1"), Some("b")]]);
        let b = mem(&[&[Some("1"), Some("b")]]);
        let d = merge_compare(a, b, &[0, 1], vec!["x".into(), "y".into()], 100).await.unwrap();
        assert_eq!((d.counts.removed, d.counts.same), (1, 1));
    }

    #[test]
    fn the_select_orders_by_the_c_collated_text_of_the_key() {
        let sql = select_sql("s", "t", &["id".into(), "n\"x".into()], &["id".into(), "n\"x".into()]);
        assert_eq!(
            sql,
            "SELECT \"id\", \"n\"\"x\" FROM \"s\".\"t\" ORDER BY (\"id\"::text) COLLATE \"C\", (\"n\"\"x\"::text) COLLATE \"C\""
        );
    }

    #[tokio::test]
    #[ignore]
    async fn compares_real_tables_in_one_session_and_across_two() {
        use crate::testing::{profile, run};
        let one = Arc::new(db::connect(&profile(false)).await.unwrap());
        let two = Arc::new(db::connect(&profile(false)).await.unwrap());
        run(
            &one,
            "DROP SCHEMA IF EXISTS hyrax_cmp CASCADE; CREATE SCHEMA hyrax_cmp;              CREATE TABLE hyrax_cmp.a (id int PRIMARY KEY, name text, extra int);              CREATE TABLE hyrax_cmp.b (id int PRIMARY KEY, name text, other int);              INSERT INTO hyrax_cmp.a SELECT g, 'n' || g, g FROM generate_series(1, 5000) g;              INSERT INTO hyrax_cmp.b SELECT g, 'n' || g, g FROM generate_series(1, 5000) g;              DELETE FROM hyrax_cmp.b WHERE id IN (9, 10, 4999);              INSERT INTO hyrax_cmp.b VALUES (6000, 'nuevo ñ', NULL), (5001, NULL, 1);              UPDATE hyrax_cmp.b SET name = 'cambiado' WHERE id IN (1, 2500);              UPDATE hyrax_cmp.b SET name = NULL WHERE id = 3",
        )
        .await;
        let keys = vec!["id".to_string()];
        for (a_session, b_session) in [(&one, &one), (&one, &two)] {
            let diff = compare(
                Target { session: a_session, schema: "hyrax_cmp", table: "a" },
                Target { session: b_session, schema: "hyrax_cmp", table: "b" },
                &keys,
                1000,
            )
            .await
            .unwrap();
            assert_eq!(diff.columns, ["id", "name"]);
            assert_eq!(diff.only_in_a, ["extra"]);
            assert_eq!(diff.only_in_b, ["other"]);
            assert_eq!((diff.scanned_a, diff.scanned_b), (5000, 5000 - 3 + 2));
            assert_eq!(diff.counts.removed, 3);
            assert_eq!(diff.counts.added, 2);
            assert_eq!(diff.counts.changed, 3);
            assert_eq!(diff.counts.same, 5000 - 3 - 3);
            assert!(!diff.truncated);
            let changed: Vec<_> = diff.rows.iter().filter(|r| r.kind == DiffKind::Changed).filter_map(|r| r.a.as_ref()?[0].clone()).collect();
            assert_eq!(changed, ["1", "2500", "3"]);
        }
        // sin transacciones abiertas tras comparar, y las dos sesiones siguen sirviendo
        assert_eq!(crate::testing::value(&one, "SELECT count(*) FROM hyrax_cmp.a").await.unwrap(), "5000");
        assert_eq!(crate::testing::value(&one, "SELECT txid_current_if_assigned() IS NULL").await.unwrap(), "t");

        // clave inexistente y tablas que no existen
        let err = compare(
            Target { session: &one, schema: "hyrax_cmp", table: "a" },
            Target { session: &one, schema: "hyrax_cmp", table: "b" },
            &["extra".to_string()],
            100,
        )
        .await
        .unwrap_err();
        assert!(err.contains("extra"), "{err}");
        let err = compare(
            Target { session: &one, schema: "hyrax_cmp", table: "nada" },
            Target { session: &one, schema: "hyrax_cmp", table: "b" },
            &keys,
            100,
        )
        .await
        .unwrap_err();
        assert!(err.contains("nada"), "{err}");
        run(&one, "DROP SCHEMA hyrax_cmp CASCADE").await;
    }
}

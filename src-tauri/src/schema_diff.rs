//! Comparación de esquemas (etapa 12): lee la estructura de dos esquemas (de la misma base o de bases distintas) y
//! calcula los cambios que hay que aplicar al destino para que quede igual que el origen. Solo lee el catálogo; el
//! resultado son cambios con sus sentencias SQL, que la interfaz ordena y ofrece como script (nunca se ejecutan aquí).
//!
//! Las definiciones se leen con `search_path` fijado al esquema de cada lado, de modo que los nombres del propio
//! esquema salen sin calificar y dos esquemas con distinto nombre se pueden comparar. El script de salida fija el
//! `search_path` al esquema destino.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use tokio_postgres::Client;

use crate::db::{err, quote_ident, quote_literal};
use crate::models::{ConstraintInfo, IndexInfo, StructColumn, TriggerInfo};
use crate::schema;

pub const MAX_TABLES: i64 = 1_000;
const MAX_OBJECTS: i64 = 5_000;

// Fases del script: el orden en que deben ejecutarse las sentencias.
pub const P_CREATE_TYPE: u8 = 10;
pub const P_ALTER_TYPE: u8 = 15;
pub const P_FUNCTION: u8 = 20;
pub const P_CREATE_SEQUENCE: u8 = 30;
pub const P_CREATE_TABLE: u8 = 40;
pub const P_DROP_TRIGGER: u8 = 45;
pub const P_DROP_FK: u8 = 50;
pub const P_DROP_CONSTRAINT: u8 = 51;
pub const P_DROP_INDEX: u8 = 55;
pub const P_DROP_COLUMN: u8 = 56;
pub const P_ADD_COLUMN: u8 = 60;
pub const P_ALTER_COLUMN: u8 = 61;
pub const P_COMMENT: u8 = 62;
pub const P_ADD_CONSTRAINT: u8 = 65;
pub const P_ADD_FK: u8 = 66;
pub const P_CREATE_INDEX: u8 = 70;
pub const P_DROP_VIEW_REPLACED: u8 = 74;
pub const P_VIEW: u8 = 75;
pub const P_CREATE_TRIGGER: u8 = 78;
pub const P_DROP_VIEW: u8 = 90;
pub const P_DROP_TABLE: u8 = 92;
pub const P_DROP_FUNCTION: u8 = 94;
pub const P_DROP_TYPE: u8 = 96;
pub const P_DROP_SEQUENCE: u8 = 97;

#[derive(Debug, Clone)]
pub struct TableSnap {
    pub name: String,
    pub persistence: String,
    pub partition_key: Option<String>,
    pub comment: Option<String>,
    pub columns: Vec<StructColumn>,
    pub constraints: Vec<ConstraintInfo>,
    /// Índices que no respaldan una restricción.
    pub indexes: Vec<IndexInfo>,
    pub triggers: Vec<TriggerInfo>,
}

#[derive(Debug, Clone)]
pub struct ViewSnap {
    pub name: String,
    pub materialized: bool,
    pub definition: String,
}

#[derive(Debug, Clone)]
pub struct FuncSnap {
    pub name: String,
    pub args: String,
    pub procedure: bool,
    pub definition: String,
}

#[derive(Debug, Clone)]
pub struct TypeSnap {
    #[allow(dead_code)]
    pub name: String,
    /// `enum`, `composite`, `domain` o `range`.
    pub kind: String,
    pub ddl: String,
    pub labels: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SeqSnap {
    #[allow(dead_code)]
    pub name: String,
    pub ddl: String,
}

#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    #[allow(dead_code)]
    pub schema: String,
    pub tables: BTreeMap<String, TableSnap>,
    pub views: BTreeMap<String, ViewSnap>,
    pub functions: BTreeMap<String, FuncSnap>,
    pub types: BTreeMap<String, TypeSnap>,
    pub sequences: BTreeMap<String, SeqSnap>,
}

impl Snapshot {
    pub fn object_count(&self) -> usize {
        self.tables.len() + self.views.len() + self.functions.len() + self.types.len() + self.sequences.len()
    }
}

#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub id: String,
    /// `table`, `column`, `constraint`, `index`, `trigger`, `view`, `function`, `type`, `sequence` o `comment`.
    pub kind: String,
    /// `create`, `drop`, `alter` o `manual` (algo que no se puede automatizar: solo lleva comentarios).
    pub action: String,
    /// Tabla a la que pertenece el cambio, para agruparlo.
    pub table: Option<String>,
    pub object: String,
    pub detail: Option<String>,
    pub statements: Vec<String>,
    pub phase: u8,
    /// Orden dentro del script (ya contempla las fases).
    pub order: u32,
    /// Borra datos o definiciones: la interfaz lo deja sin marcar.
    pub destructive: bool,
    /// Código de un aviso que la interfaz traduce (`not_null_no_default`, `type_change`…).
    pub warning: Option<String>,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Comparison {
    pub changes: Vec<Change>,
    pub source_objects: usize,
    pub target_objects: usize,
    /// Objetos que existen en los dos lados y no tienen diferencias.
    pub identical: usize,
}

// ---------------------------------------------------------------------------------------------
// Normalización
// ---------------------------------------------------------------------------------------------

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$'
}

/// Quita el calificador del esquema (`"esquema".` o `esquema.`) de una definición, para poder comparar dos esquemas
/// con distinto nombre. El nombre sin comillas solo se quita cuando empieza una palabra.
pub fn strip_schema(text: &str, schema: &str) -> String {
    let quoted = format!("\"{}\".", schema.replace('"', "\"\""));
    let text = text.replace(&quoted, "");
    let simple = !schema.is_empty() && schema.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if !simple {
        return text;
    }
    let plain = format!("{schema}.");
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    let mut previous: Option<char> = None;
    while let Some(pos) = rest.find(&plain) {
        let before = rest[..pos].chars().last().or(previous);
        let attached = before.is_some_and(|c| is_ident_char(c) || c == '"' || c == '.');
        out.push_str(&rest[..pos]);
        if attached {
            out.push_str(&plain);
        }
        previous = plain.chars().last();
        rest = &rest[pos + plain.len()..];
    }
    out.push_str(rest);
    out
}

fn same_text(a: &str, b: &str) -> bool {
    a.trim() == b.trim()
}

// ---------------------------------------------------------------------------------------------
// Lectura
// ---------------------------------------------------------------------------------------------

async fn collect(client: &Client, schema: &str) -> Result<Snapshot, String> {
    let mut snap = Snapshot { schema: schema.to_string(), ..Snapshot::default() };

    let rows = client
        .query(
            "SELECT c.oid, c.relname::text, c.relpersistence::text, \
                    CASE WHEN c.relkind = 'p' THEN pg_get_partkeydef(c.oid) END, obj_description(c.oid, 'pg_class') \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relkind IN ('r','p') AND NOT c.relispartition ORDER BY c.relname LIMIT $2",
            &[&schema, &(MAX_TABLES + 1)],
        )
        .await
        .map_err(err)?;
    if rows.len() as i64 > MAX_TABLES {
        return Err("El esquema tiene demasiadas tablas para compararlo (el máximo es 1000).".to_string());
    }
    for r in &rows {
        let oid: u32 = r.get(0);
        let name: String = r.get(1);
        let indexes: Vec<IndexInfo> = schema::fetch_indexes(client, oid)
            .await?
            .into_iter()
            .filter(|i| !i.backs_constraint && !i.primary)
            .map(|mut i| {
                i.definition = strip_schema(&i.definition, schema);
                i
            })
            .collect();
        let triggers: Vec<TriggerInfo> = schema::fetch_triggers(client, oid)
            .await?
            .into_iter()
            .map(|mut t| {
                t.definition = strip_schema(&t.definition, schema);
                t
            })
            .collect();
        snap.tables.insert(
            name.clone(),
            TableSnap {
                name,
                persistence: r.get(2),
                partition_key: r.get(3),
                comment: r.get(4),
                columns: schema::fetch_columns(client, oid).await?,
                constraints: schema::fetch_constraints(client, oid).await?,
                indexes,
                triggers,
            },
        );
    }

    let rows = client
        .query(
            "SELECT c.relname::text, c.relkind::text, pg_get_viewdef(c.oid, true) \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relkind IN ('v','m') ORDER BY c.relname LIMIT $2",
            &[&schema, &MAX_OBJECTS],
        )
        .await
        .map_err(err)?;
    for r in &rows {
        let name: String = r.get(0);
        let kind: String = r.get(1);
        snap.views.insert(
            name.clone(),
            ViewSnap { name, materialized: kind == "m", definition: r.get::<_, String>(2).trim_end_matches(';').trim().to_string() },
        );
    }

    let rows = client
        .query(
            "SELECT p.proname::text, pg_get_function_identity_arguments(p.oid), p.prokind::text, pg_get_functiondef(p.oid) \
             FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
             WHERE n.nspname = $1 AND p.prokind IN ('f','p') \
               AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.objid = p.oid AND d.classid = 'pg_proc'::regclass AND d.deptype = 'e') \
             ORDER BY 1, 2 LIMIT $2",
            &[&schema, &MAX_OBJECTS],
        )
        .await
        .map_err(err)?;
    for r in &rows {
        let name: String = r.get(0);
        let args: String = r.get(1);
        let kind: String = r.get(2);
        let definition = strip_schema(&r.get::<_, String>(3), schema);
        snap.functions.insert(
            format!("{name}({args})"),
            FuncSnap { name, args, procedure: kind == "p", definition: definition.trim().trim_end_matches(';').to_string() },
        );
    }

    let rows = client
        .query(
            "SELECT ty.oid, ty.typname::text, ty.typtype::text FROM pg_type ty JOIN pg_namespace n ON n.oid = ty.typnamespace \
             WHERE n.nspname = $1 AND (ty.typtype IN ('e','d','r') OR (ty.typtype = 'c' AND EXISTS ( \
                   SELECT 1 FROM pg_class c WHERE c.oid = ty.typrelid AND c.relkind = 'c'))) \
               AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.objid = ty.oid AND d.classid = 'pg_type'::regclass AND d.deptype = 'e') \
             ORDER BY 2 LIMIT $2",
            &[&schema, &MAX_OBJECTS],
        )
        .await
        .map_err(err)?;
    for r in &rows {
        let oid: u32 = r.get(0);
        let name: String = r.get(1);
        let typtype: String = r.get(2);
        let kind = match typtype.as_str() {
            "e" => "enum",
            "d" => "domain",
            "r" => "range",
            _ => "composite",
        };
        let ddl = strip_schema(&schema::secondary_ddl(client, if kind == "domain" { "domain" } else { "type" }, oid).await?, schema);
        let labels = if kind == "enum" {
            client
                .query("SELECT enumlabel::text FROM pg_enum WHERE enumtypid = $1 ORDER BY enumsortorder", &[&oid])
                .await
                .map_err(err)?
                .iter()
                .map(|l| l.get::<_, String>(0))
                .collect()
        } else {
            Vec::new()
        };
        snap.types.insert(name.clone(), TypeSnap { name, kind: kind.to_string(), ddl: ddl.trim().to_string(), labels });
    }

    let rows = client
        .query(
            "SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relkind = 'S' \
               AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.objid = c.oid AND d.classid = 'pg_class'::regclass \
                               AND d.deptype IN ('a','i')) ORDER BY 1 LIMIT $2",
            &[&schema, &MAX_OBJECTS],
        )
        .await
        .map_err(err)?;
    for r in &rows {
        let name: String = r.get(0);
        let ddl = strip_schema(&schema::object_ddl(client, schema, &name, "sequence", None).await?, schema);
        snap.sequences.insert(name.clone(), SeqSnap { name, ddl: ddl.trim().to_string() });
    }
    Ok(snap)
}

/// Estructura de un esquema, leída en una transacción de solo lectura con `search_path` igual al esquema.
pub async fn snapshot(client: &Client, schema: &str) -> Result<Snapshot, String> {
    client
        .batch_execute(&format!("BEGIN READ ONLY; SET LOCAL search_path TO {}, pg_catalog;", quote_ident(schema)))
        .await
        .map_err(err)?;
    let result = collect(client, schema).await;
    let _ = client.batch_execute("ROLLBACK").await;
    result
}

// ---------------------------------------------------------------------------------------------
// Diferencias
// ---------------------------------------------------------------------------------------------

struct Out {
    changes: Vec<Change>,
}

impl Out {
    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        kind: &str,
        action: &str,
        table: Option<&str>,
        object: &str,
        detail: Option<String>,
        statements: Vec<String>,
        phase: u8,
        destructive: bool,
        warning: Option<&str>,
    ) {
        let id = format!("{kind}:{action}:{}:{object}:{phase}", table.unwrap_or(""));
        self.changes.push(Change {
            id,
            kind: kind.to_string(),
            action: action.to_string(),
            table: table.map(str::to_string),
            object: object.to_string(),
            detail,
            statements,
            phase,
            order: 0,
            destructive,
            warning: warning.map(str::to_string),
        });
    }
}

fn comment_lines(text: &str) -> Vec<String> {
    text.lines().map(|l| format!("-- {l}")).collect()
}

/// Columna con `serial` cuando su valor por omisión es la secuencia estándar de la propia columna: la secuencia
/// pertenece a la columna y no se crea por separado.
fn column_line(table: &str, c: &StructColumn) -> String {
    if c.identity.is_none() && !c.generated {
        if let Some(default) = &c.default {
            let standard = format!("nextval('{table}_{}_seq'::regclass)", c.name);
            if default == &standard {
                let serial = match c.data_type.as_str() {
                    "smallint" => Some("smallserial"),
                    "integer" => Some("serial"),
                    "bigint" => Some("bigserial"),
                    _ => None,
                };
                if let Some(s) = serial {
                    return format!("{} {s}", quote_ident(&c.name));
                }
            }
        }
    }
    schema::column_ddl(c, c.default.as_deref())
}

fn create_table_statements(t: &TableSnap, target: &str) -> Vec<String> {
    let tq = format!("{}.{}", quote_ident(target), quote_ident(&t.name));
    let mut lines: Vec<String> = t.columns.iter().map(|c| format!("    {}", column_line(&t.name, c))).collect();
    for c in t.constraints.iter().filter(|c| c.kind != "foreign") {
        lines.push(format!("    CONSTRAINT {} {}", quote_ident(&c.name), c.definition));
    }
    let head = if t.persistence == "u" { "CREATE UNLOGGED TABLE" } else { "CREATE TABLE" };
    let mut sql = format!("{head} {tq} (\n{}\n)", lines.join(",\n"));
    if let Some(key) = &t.partition_key {
        sql.push_str(&format!("\nPARTITION BY {key}"));
    }
    sql.push(';');
    let mut out = vec![sql];
    if let Some(text) = &t.comment {
        out.push(format!("COMMENT ON TABLE {tq} IS {};", quote_literal(text)));
    }
    for c in &t.columns {
        if let Some(text) = &c.comment {
            out.push(format!("COMMENT ON COLUMN {tq}.{} IS {};", quote_ident(&c.name), quote_literal(text)));
        }
    }
    out
}

fn add_constraint_sql(tq: &str, c: &ConstraintInfo) -> String {
    let not_valid = if !c.validated && c.kind != "primary" && c.kind != "unique" { " NOT VALID" } else { "" };
    format!("ALTER TABLE {tq} ADD CONSTRAINT {} {}{not_valid};", quote_ident(&c.name), c.definition)
}

fn column_changes(out: &mut Out, tq: &str, table: &str, a: &StructColumn, b: &StructColumn) {
    let col = quote_ident(&a.name);
    let mut statements = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let mut warning: Option<&str> = None;
    let mut manual: Vec<&str> = Vec::new();

    if a.generated != b.generated || (a.generated && a.default != b.default) {
        manual.push("manual_generated");
    }
    if a.collation != b.collation {
        manual.push("manual_collation");
    }
    if a.data_type != b.data_type && !a.generated {
        statements.push(format!("ALTER TABLE {tq} ALTER COLUMN {col} TYPE {} USING {col}::{};", a.data_type, a.data_type));
        notes.push(format!("{} → {}", b.data_type, a.data_type));
        warning = Some("type_change");
    }
    if a.identity != b.identity {
        match (&a.identity, &b.identity) {
            (Some(kind), None) => statements.push(format!("ALTER TABLE {tq} ALTER COLUMN {col} ADD GENERATED {kind} AS IDENTITY;")),
            (None, Some(_)) => statements.push(format!("ALTER TABLE {tq} ALTER COLUMN {col} DROP IDENTITY IF EXISTS;")),
            (Some(kind), Some(_)) => statements.push(format!("ALTER TABLE {tq} ALTER COLUMN {col} SET GENERATED {kind};")),
            (None, None) => {}
        }
        notes.push("identity".to_string());
    }
    if a.identity.is_none() && b.identity.is_none() && !a.generated && !b.generated && a.default != b.default {
        match &a.default {
            Some(d) => statements.push(format!("ALTER TABLE {tq} ALTER COLUMN {col} SET DEFAULT {d};")),
            None => statements.push(format!("ALTER TABLE {tq} ALTER COLUMN {col} DROP DEFAULT;")),
        }
        notes.push("default".to_string());
    }
    if a.nullable != b.nullable {
        if a.nullable {
            statements.push(format!("ALTER TABLE {tq} ALTER COLUMN {col} DROP NOT NULL;"));
            notes.push("null".to_string());
        } else {
            statements.push(format!("ALTER TABLE {tq} ALTER COLUMN {col} SET NOT NULL;"));
            notes.push("not null".to_string());
            warning = warning.or(Some("set_not_null"));
        }
    }
    if !statements.is_empty() {
        out.add("column", "alter", Some(table), &a.name, Some(notes.join(" · ")), statements, P_ALTER_COLUMN, false, warning);
    }
    for code in manual {
        out.add("column", "manual", Some(table), &a.name, None, Vec::new(), P_ALTER_COLUMN, false, Some(code));
    }
    if a.comment != b.comment {
        let st = match &a.comment {
            Some(text) => format!("COMMENT ON COLUMN {tq}.{col} IS {};", quote_literal(text)),
            None => format!("COMMENT ON COLUMN {tq}.{col} IS NULL;"),
        };
        out.add("comment", "alter", Some(table), &a.name, None, vec![st], P_COMMENT, false, None);
    }
}

fn diff_table(out: &mut Out, a: &TableSnap, b: &TableSnap, target: &str) {
    let tq = format!("{}.{}", quote_ident(target), quote_ident(&a.name));
    let name = a.name.as_str();

    if a.persistence != b.persistence || a.partition_key != b.partition_key {
        out.add(
            "table",
            "manual",
            Some(name),
            name,
            None,
            Vec::new(),
            P_ALTER_COLUMN,
            false,
            Some("manual_table_kind"),
        );
    }

    // columnas
    let b_cols: BTreeMap<&str, &StructColumn> = b.columns.iter().map(|c| (c.name.as_str(), c)).collect();
    let a_cols: BTreeSet<&str> = a.columns.iter().map(|c| c.name.as_str()).collect();
    for c in &a.columns {
        match b_cols.get(c.name.as_str()) {
            None => {
                let warning = (!c.nullable && c.default.is_none() && c.identity.is_none()).then_some("not_null_no_default");
                out.add(
                    "column",
                    "create",
                    Some(name),
                    &c.name,
                    Some(c.data_type.clone()),
                    vec![format!("ALTER TABLE {tq} ADD COLUMN {};", column_line(name, c))],
                    P_ADD_COLUMN,
                    false,
                    warning,
                );
                if let Some(text) = &c.comment {
                    out.add(
                        "comment",
                        "create",
                        Some(name),
                        &c.name,
                        None,
                        vec![format!("COMMENT ON COLUMN {tq}.{} IS {};", quote_ident(&c.name), quote_literal(text))],
                        P_COMMENT,
                        false,
                        None,
                    );
                }
            }
            Some(bc) => column_changes(out, &tq, name, c, bc),
        }
    }
    for c in &b.columns {
        if !a_cols.contains(c.name.as_str()) {
            out.add(
                "column",
                "drop",
                Some(name),
                &c.name,
                Some(c.data_type.clone()),
                vec![format!("ALTER TABLE {tq} DROP COLUMN {};", quote_ident(&c.name))],
                P_DROP_COLUMN,
                true,
                None,
            );
        }
    }
    if a.comment != b.comment {
        let st = match &a.comment {
            Some(text) => format!("COMMENT ON TABLE {tq} IS {};", quote_literal(text)),
            None => format!("COMMENT ON TABLE {tq} IS NULL;"),
        };
        out.add("comment", "alter", Some(name), name, None, vec![st], P_COMMENT, false, None);
    }

    // restricciones: por nombre; si la definición cambia se borra y se vuelve a crear
    let b_con: BTreeMap<&str, &ConstraintInfo> = b.constraints.iter().map(|c| (c.name.as_str(), c)).collect();
    let a_con: BTreeMap<&str, &ConstraintInfo> = a.constraints.iter().map(|c| (c.name.as_str(), c)).collect();
    for c in &a.constraints {
        let add_phase = if c.kind == "foreign" { P_ADD_FK } else { P_ADD_CONSTRAINT };
        match b_con.get(c.name.as_str()) {
            None => out.add("constraint", "create", Some(name), &c.name, Some(c.kind.clone()), vec![add_constraint_sql(&tq, c)], add_phase, false, None),
            Some(bc) if !same_text(&bc.definition, &c.definition) => {
                let drop_phase = if bc.kind == "foreign" { P_DROP_FK } else { P_DROP_CONSTRAINT };
                out.add(
                    "constraint",
                    "drop",
                    Some(name),
                    &c.name,
                    Some("replace".to_string()),
                    vec![format!("ALTER TABLE {tq} DROP CONSTRAINT {};", quote_ident(&c.name))],
                    drop_phase,
                    false,
                    None,
                );
                out.add("constraint", "create", Some(name), &c.name, Some("replace".to_string()), vec![add_constraint_sql(&tq, c)], add_phase, false, None);
            }
            Some(_) => {}
        }
    }
    for c in &b.constraints {
        if !a_con.contains_key(c.name.as_str()) {
            let phase = if c.kind == "foreign" { P_DROP_FK } else { P_DROP_CONSTRAINT };
            out.add(
                "constraint",
                "drop",
                Some(name),
                &c.name,
                Some(c.kind.clone()),
                vec![format!("ALTER TABLE {tq} DROP CONSTRAINT {};", quote_ident(&c.name))],
                phase,
                true,
                None,
            );
        }
    }

    // índices
    let b_idx: BTreeMap<&str, &IndexInfo> = b.indexes.iter().map(|i| (i.name.as_str(), i)).collect();
    let a_idx: BTreeMap<&str, &IndexInfo> = a.indexes.iter().map(|i| (i.name.as_str(), i)).collect();
    for i in &a.indexes {
        match b_idx.get(i.name.as_str()) {
            None => out.add("index", "create", Some(name), &i.name, None, vec![format!("{};", i.definition)], P_CREATE_INDEX, false, None),
            Some(bi) if !same_text(&bi.definition, &i.definition) => {
                out.add(
                    "index",
                    "drop",
                    Some(name),
                    &i.name,
                    Some("replace".to_string()),
                    vec![format!("DROP INDEX IF EXISTS {}.{};", quote_ident(target), quote_ident(&i.name))],
                    P_DROP_INDEX,
                    false,
                    None,
                );
                out.add("index", "create", Some(name), &i.name, Some("replace".to_string()), vec![format!("{};", i.definition)], P_CREATE_INDEX, false, None);
            }
            Some(_) => {}
        }
    }
    for i in &b.indexes {
        if !a_idx.contains_key(i.name.as_str()) {
            out.add(
                "index",
                "drop",
                Some(name),
                &i.name,
                None,
                vec![format!("DROP INDEX IF EXISTS {}.{};", quote_ident(target), quote_ident(&i.name))],
                P_DROP_INDEX,
                true,
                None,
            );
        }
    }

    // triggers
    let b_trg: BTreeMap<&str, &TriggerInfo> = b.triggers.iter().map(|t| (t.name.as_str(), t)).collect();
    let a_trg: BTreeMap<&str, &TriggerInfo> = a.triggers.iter().map(|t| (t.name.as_str(), t)).collect();
    let toggle = |t: &TriggerInfo| {
        (!t.enabled).then(|| format!("ALTER TABLE {tq} DISABLE TRIGGER {};", quote_ident(&t.name)))
    };
    for t in &a.triggers {
        let mut create = vec![format!("{};", t.definition)];
        create.extend(toggle(t));
        match b_trg.get(t.name.as_str()) {
            None => out.add("trigger", "create", Some(name), &t.name, None, create, P_CREATE_TRIGGER, false, None),
            Some(bt) if !same_text(&bt.definition, &t.definition) => {
                out.add(
                    "trigger",
                    "drop",
                    Some(name),
                    &t.name,
                    Some("replace".to_string()),
                    vec![format!("DROP TRIGGER IF EXISTS {} ON {tq};", quote_ident(&t.name))],
                    P_DROP_TRIGGER,
                    false,
                    None,
                );
                out.add("trigger", "create", Some(name), &t.name, Some("replace".to_string()), create, P_CREATE_TRIGGER, false, None);
            }
            Some(bt) if bt.enabled != t.enabled => {
                let st = if t.enabled { "ENABLE" } else { "DISABLE" };
                out.add(
                    "trigger",
                    "alter",
                    Some(name),
                    &t.name,
                    Some(st.to_lowercase()),
                    vec![format!("ALTER TABLE {tq} {st} TRIGGER {};", quote_ident(&t.name))],
                    P_CREATE_TRIGGER,
                    false,
                    None,
                );
            }
            Some(_) => {}
        }
    }
    for t in &b.triggers {
        if !a_trg.contains_key(t.name.as_str()) {
            out.add(
                "trigger",
                "drop",
                Some(name),
                &t.name,
                None,
                vec![format!("DROP TRIGGER IF EXISTS {} ON {tq};", quote_ident(&t.name))],
                P_DROP_TRIGGER,
                true,
                None,
            );
        }
    }
}

/// Orden de creación de vistas: una vista que menciona a otra nueva va después de ella.
fn view_order(names: &[&ViewSnap]) -> Vec<String> {
    let mentions = |text: &str, name: &str| {
        let mut rest = text;
        while let Some(pos) = rest.find(name) {
            let before = rest[..pos].chars().last();
            let after = rest[pos + name.len()..].chars().next();
            if !before.is_some_and(is_ident_char) && !after.is_some_and(is_ident_char) {
                return true;
            }
            rest = &rest[pos + name.len()..];
        }
        false
    };
    let mut pending: Vec<&ViewSnap> = names.to_vec();
    let mut ordered: Vec<String> = Vec::new();
    while !pending.is_empty() {
        let ready: Vec<usize> = pending
            .iter()
            .enumerate()
            .filter(|(_, v)| {
                !pending.iter().any(|o| o.name != v.name && mentions(&v.definition, &o.name))
            })
            .map(|(i, _)| i)
            .collect();
        // si hay un ciclo (o una mención falsa) se sigue por el orden alfabético para no quedarse en bucle
        let take = ready.first().copied().unwrap_or(0);
        ordered.push(pending.remove(take).name.clone());
    }
    ordered
}

fn create_view_sql(v: &ViewSnap, target: &str, replace: bool) -> String {
    let vq = format!("{}.{}", quote_ident(target), quote_ident(&v.name));
    if v.materialized {
        format!("CREATE MATERIALIZED VIEW {vq} AS\n{}\nWITH DATA;", v.definition)
    } else if replace {
        format!("CREATE OR REPLACE VIEW {vq} AS\n{};", v.definition)
    } else {
        format!("CREATE VIEW {vq} AS\n{};", v.definition)
    }
}

fn drop_view_sql(v: &ViewSnap, target: &str) -> String {
    let kind = if v.materialized { "MATERIALIZED VIEW" } else { "VIEW" };
    format!("DROP {kind} IF EXISTS {}.{};", quote_ident(target), quote_ident(&v.name))
}

fn drop_function_sql(f: &FuncSnap, target: &str) -> String {
    let kind = if f.procedure { "PROCEDURE" } else { "FUNCTION" };
    format!("DROP {kind} IF EXISTS {}.{}({});", quote_ident(target), quote_ident(&f.name), f.args)
}

/// Cambios que hay que aplicar a `b` (destino) para que quede como `a` (origen). Devuelve los cambios ya ordenados.
pub fn diff(a: &Snapshot, b: &Snapshot, target: &str) -> (Vec<Change>, usize) {
    let mut out = Out { changes: Vec::new() };
    let mut identical = 0usize;

    // --- tipos
    for (name, t) in &a.types {
        let tq = format!("{}.{}", quote_ident(target), quote_ident(name));
        match b.types.get(name) {
            None => out.add("type", "create", None, name, Some(t.kind.clone()), vec![t.ddl.clone()], P_CREATE_TYPE, false, None),
            Some(bt) if t.kind == "enum" && bt.kind == "enum" => {
                let added: Vec<&String> = t.labels.iter().filter(|l| !bt.labels.contains(l)).collect();
                let removed: Vec<&String> = bt.labels.iter().filter(|l| !t.labels.contains(l)).collect();
                if added.is_empty() && removed.is_empty() {
                    identical += 1;
                }
                if !added.is_empty() {
                    let st = added.iter().map(|l| format!("ALTER TYPE {tq} ADD VALUE IF NOT EXISTS {};", quote_literal(l))).collect();
                    out.add("type", "alter", None, name, Some(added.iter().map(|l| l.as_str()).collect::<Vec<_>>().join(", ")), st, P_ALTER_TYPE, false, Some("enum_add"));
                }
                if !removed.is_empty() {
                    out.add(
                        "type",
                        "manual",
                        None,
                        name,
                        Some(removed.iter().map(|l| l.as_str()).collect::<Vec<_>>().join(", ")),
                        Vec::new(),
                        P_ALTER_TYPE,
                        false,
                        Some("manual_enum_remove"),
                    );
                }
            }
            Some(bt) if !same_text(&bt.ddl, &t.ddl) => out.add(
                "type",
                "manual",
                None,
                name,
                Some(t.kind.clone()),
                comment_lines(&t.ddl),
                P_ALTER_TYPE,
                false,
                Some("manual_type"),
            ),
            Some(_) => identical += 1,
        }
    }
    for (name, t) in &b.types {
        if !a.types.contains_key(name) {
            out.add(
                "type",
                "drop",
                None,
                name,
                Some(t.kind.clone()),
                vec![format!("DROP TYPE IF EXISTS {}.{};", quote_ident(target), quote_ident(name))],
                P_DROP_TYPE,
                true,
                None,
            );
        }
    }

    // --- funciones y procedimientos
    for (key, f) in &a.functions {
        match b.functions.get(key) {
            None => out.add("function", "create", None, key, None, vec![format!("{};", f.definition)], P_FUNCTION, false, None),
            Some(bf) if !same_text(&bf.definition, &f.definition) => {
                out.add("function", "alter", None, key, None, vec![format!("{};", f.definition)], P_FUNCTION, false, Some("function_replace"))
            }
            Some(_) => identical += 1,
        }
    }
    for (key, f) in &b.functions {
        if !a.functions.contains_key(key) {
            out.add("function", "drop", None, key, None, vec![drop_function_sql(f, target)], P_DROP_FUNCTION, true, None);
        }
    }

    // --- secuencias
    for (name, s) in &a.sequences {
        match b.sequences.get(name) {
            None => out.add("sequence", "create", None, name, None, vec![s.ddl.clone()], P_CREATE_SEQUENCE, false, None),
            Some(bs) if !same_text(&bs.ddl, &s.ddl) => out.add(
                "sequence",
                "manual",
                None,
                name,
                None,
                comment_lines(&s.ddl),
                P_CREATE_SEQUENCE,
                false,
                Some("manual_sequence"),
            ),
            Some(_) => identical += 1,
        }
    }
    for name in b.sequences.keys() {
        if !a.sequences.contains_key(name) {
            out.add(
                "sequence",
                "drop",
                None,
                name,
                None,
                vec![format!("DROP SEQUENCE IF EXISTS {}.{};", quote_ident(target), quote_ident(name))],
                P_DROP_SEQUENCE,
                true,
                None,
            );
        }
    }

    // --- tablas
    for (name, t) in &a.tables {
        match b.tables.get(name) {
            None => {
                out.add("table", "create", Some(name), name, None, create_table_statements(t, target), P_CREATE_TABLE, false, None);
                let tq = format!("{}.{}", quote_ident(target), quote_ident(name));
                for c in t.constraints.iter().filter(|c| c.kind == "foreign") {
                    out.add("constraint", "create", Some(name), &c.name, Some(c.kind.clone()), vec![add_constraint_sql(&tq, c)], P_ADD_FK, false, None);
                }
                for i in &t.indexes {
                    out.add("index", "create", Some(name), &i.name, None, vec![format!("{};", i.definition)], P_CREATE_INDEX, false, None);
                }
                for tr in &t.triggers {
                    let mut st = vec![format!("{};", tr.definition)];
                    if !tr.enabled {
                        st.push(format!("ALTER TABLE {tq} DISABLE TRIGGER {};", quote_ident(&tr.name)));
                    }
                    out.add("trigger", "create", Some(name), &tr.name, None, st, P_CREATE_TRIGGER, false, None);
                }
            }
            Some(bt) => {
                let before = out.changes.len();
                diff_table(&mut out, t, bt, target);
                if out.changes.len() == before {
                    identical += 1;
                }
            }
        }
    }
    // las tablas que sobran se borran empezando por las que referencian a otras
    let removed: Vec<&TableSnap> = b.tables.values().filter(|t| !a.tables.contains_key(&t.name)).collect();
    let mut pending: Vec<&TableSnap> = removed.clone();
    let mut ordered: Vec<&TableSnap> = Vec::new();
    while !pending.is_empty() {
        let referenced_by_pending = |t: &TableSnap| {
            pending.iter().any(|o| {
                o.name != t.name
                    && o.constraints.iter().any(|c| c.kind == "foreign" && references(&c.definition, &t.name))
            })
        };
        let pos = pending.iter().position(|t| !referenced_by_pending(t)).unwrap_or(0);
        ordered.push(pending.remove(pos));
    }
    for t in ordered {
        out.add(
            "table",
            "drop",
            Some(&t.name),
            &t.name,
            None,
            vec![format!("DROP TABLE IF EXISTS {}.{};", quote_ident(target), quote_ident(&t.name))],
            P_DROP_TABLE,
            true,
            None,
        );
    }

    // --- vistas: las nuevas y las modificadas se aplican juntas, de modo que cada una va después de las que usa
    let mut to_apply: Vec<&ViewSnap> = Vec::new();
    for (name, v) in &a.views {
        match b.views.get(name) {
            None => to_apply.push(v),
            Some(bv) if v.materialized != bv.materialized || !same_text(&v.definition, &bv.definition) => to_apply.push(v),
            Some(_) => identical += 1,
        }
    }
    for name in view_order(&to_apply) {
        let v = &a.views[&name];
        match b.views.get(&name) {
            None => out.add(
                "view",
                "create",
                None,
                &v.name,
                Some(if v.materialized { "materialized" } else { "view" }.to_string()),
                vec![create_view_sql(v, target, false)],
                P_VIEW,
                false,
                None,
            ),
            Some(bv) if v.materialized || bv.materialized => {
                // una vista materializada no se puede reemplazar: se borra la anterior y se crea la nueva
                out.add("view", "drop", None, &name, Some("replace".to_string()), vec![drop_view_sql(bv, target)], P_DROP_VIEW_REPLACED, false, None);
                out.add("view", "create", None, &name, Some("replace".to_string()), vec![create_view_sql(v, target, false)], P_VIEW, false, None);
            }
            Some(_) => out.add("view", "alter", None, &name, None, vec![create_view_sql(v, target, true)], P_VIEW, false, Some("view_replace")),
        }
    }
    for (name, v) in &b.views {
        if !a.views.contains_key(name) {
            out.add("view", "drop", None, name, None, vec![drop_view_sql(v, target)], P_DROP_VIEW, true, None);
        }
    }

    // El orden final: por fase y, dentro de cada una, el de inserción (que ya respeta las dependencias).
    let mut changes = out.changes;
    changes.sort_by_key(|c| c.phase);
    for (i, c) in changes.iter_mut().enumerate() {
        c.order = i as u32;
    }
    (changes, identical)
}

/// ¿La definición de una clave foránea apunta a esta tabla? (`REFERENCES tabla(` o `REFERENCES "tabla"(`).
fn references(definition: &str, table: &str) -> bool {
    let Some(pos) = definition.find("REFERENCES ") else { return false };
    let target = definition[pos + "REFERENCES ".len()..].trim_start();
    let name: String = if let Some(rest) = target.strip_prefix('"') {
        rest.split('"').next().unwrap_or("").to_string()
    } else {
        target.chars().take_while(|c| is_ident_char(*c)).collect()
    };
    name == table
}

/// Compara dos esquemas: el origen es lo que se quiere y el destino es lo que se va a modificar.
pub async fn compare(
    source: &Client,
    source_schema: &str,
    target: &Client,
    target_schema: &str,
    same_connection: bool,
) -> Result<Comparison, String> {
    let a = snapshot(source, source_schema).await?;
    let b = if same_connection { snapshot(source, target_schema).await? } else { snapshot(target, target_schema).await? };
    let (changes, identical) = diff(&a, &b, target_schema);
    Ok(Comparison { changes, source_objects: a.object_count(), target_objects: b.object_count(), identical })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, ty: &str, nullable: bool) -> StructColumn {
        StructColumn {
            name: name.into(),
            data_type: ty.into(),
            nullable,
            default: None,
            is_primary_key: false,
            identity: None,
            generated: false,
            collation: None,
            comment: None,
        }
    }

    fn con(name: &str, kind: &str, def: &str) -> ConstraintInfo {
        ConstraintInfo { name: name.into(), kind: kind.into(), definition: def.into(), validated: true }
    }

    fn table(name: &str, columns: Vec<StructColumn>) -> TableSnap {
        TableSnap {
            name: name.into(),
            persistence: "p".into(),
            partition_key: None,
            comment: None,
            columns,
            constraints: vec![],
            indexes: vec![],
            triggers: vec![],
        }
    }

    fn snap(tables: Vec<TableSnap>) -> Snapshot {
        Snapshot { schema: "s".into(), tables: tables.into_iter().map(|t| (t.name.clone(), t)).collect(), ..Snapshot::default() }
    }

    fn find<'a>(changes: &'a [Change], kind: &str, action: &str, object: &str) -> &'a Change {
        changes
            .iter()
            .find(|c| c.kind == kind && c.action == action && c.object == object)
            .unwrap_or_else(|| panic!("falta {kind}/{action}/{object} en {changes:#?}"))
    }

    #[test]
    fn schema_qualifiers_are_stripped_for_comparison() {
        assert_eq!(strip_schema("CREATE INDEX i ON public.orders USING btree (a)", "public"), "CREATE INDEX i ON orders USING btree (a)");
        assert_eq!(strip_schema("ON \"My Schema\".t (a)", "My Schema"), "ON t (a)");
        assert_eq!(strip_schema("ON other.public.t", "public"), "ON other.public.t");
        assert_eq!(strip_schema("x_public.t and public.t", "public"), "x_public.t and t");
        assert_eq!(strip_schema("sin nada", "public"), "sin nada");
    }

    #[test]
    fn identical_schemas_have_no_changes() {
        let t = table("a", vec![col("id", "integer", false)]);
        let (changes, identical) = diff(&snap(vec![t.clone()]), &snap(vec![t]), "s");
        assert!(changes.is_empty());
        assert_eq!(identical, 1);
    }

    #[test]
    fn a_new_table_is_created_with_its_keys_and_foreign_keys_later() {
        let mut t = table("orders", vec![col("id", "integer", false), col("customer_id", "integer", true)]);
        t.constraints = vec![con("orders_pkey", "primary", "PRIMARY KEY (id)"), con("orders_c_fk", "foreign", "FOREIGN KEY (customer_id) REFERENCES customers(id)")];
        t.indexes = vec![IndexInfo {
            name: "orders_c_idx".into(),
            definition: "CREATE INDEX orders_c_idx ON orders USING btree (customer_id)".into(),
            unique: false,
            primary: false,
            valid: true,
            size_bytes: 0,
            backs_constraint: false,
        }];
        let (changes, _) = diff(&snap(vec![t]), &snap(vec![]), "dest");
        let create = find(&changes, "table", "create", "orders");
        assert_eq!(create.phase, P_CREATE_TABLE);
        assert!(create.statements[0].starts_with("CREATE TABLE \"dest\".\"orders\" ("));
        assert!(create.statements[0].contains("CONSTRAINT \"orders_pkey\" PRIMARY KEY (id)"));
        assert!(!create.statements[0].contains("FOREIGN KEY"));
        let fk = find(&changes, "constraint", "create", "orders_c_fk");
        assert_eq!(fk.phase, P_ADD_FK);
        assert!(fk.statements[0].contains("ADD CONSTRAINT \"orders_c_fk\" FOREIGN KEY"));
        assert!(find(&changes, "index", "create", "orders_c_idx").order > create.order);
        assert!(fk.order > create.order);
    }

    #[test]
    fn serial_columns_are_recreated_as_serial() {
        let mut id = col("id", "integer", false);
        id.default = Some("nextval('orders_id_seq'::regclass)".into());
        let (changes, _) = diff(&snap(vec![table("orders", vec![id])]), &snap(vec![]), "s");
        assert!(find(&changes, "table", "create", "orders").statements[0].contains("\"id\" serial"));
    }

    #[test]
    fn column_differences_become_alter_statements() {
        let a = table(
            "t",
            vec![col("id", "bigint", false), col("name", "text", false), col("extra", "text", true), {
                let mut c = col("qty", "integer", true);
                c.default = Some("0".into());
                c
            }],
        );
        let b = table("t", vec![col("id", "integer", false), col("name", "text", true), col("old", "text", true), col("qty", "integer", true)]);
        let (changes, _) = diff(&snap(vec![a]), &snap(vec![b]), "s");
        let id = find(&changes, "column", "alter", "id");
        assert!(id.statements[0].contains("TYPE bigint USING \"id\"::bigint"));
        assert_eq!(id.warning.as_deref(), Some("type_change"));
        let name = find(&changes, "column", "alter", "name");
        assert!(name.statements[0].ends_with("SET NOT NULL;"));
        assert_eq!(name.warning.as_deref(), Some("set_not_null"));
        assert!(find(&changes, "column", "alter", "qty").statements[0].contains("SET DEFAULT 0"));
        assert_eq!(find(&changes, "column", "create", "extra").phase, P_ADD_COLUMN);
        let drop = find(&changes, "column", "drop", "old");
        assert!(drop.destructive);
        assert_eq!(drop.statements[0], "ALTER TABLE \"s\".\"t\" DROP COLUMN \"old\";");
    }

    #[test]
    fn a_new_not_null_column_without_default_warns() {
        let a = table("t", vec![col("id", "integer", false), col("code", "text", false)]);
        let b = table("t", vec![col("id", "integer", false)]);
        let (changes, _) = diff(&snap(vec![a]), &snap(vec![b]), "s");
        assert_eq!(find(&changes, "column", "create", "code").warning.as_deref(), Some("not_null_no_default"));
    }

    #[test]
    fn a_changed_constraint_is_dropped_and_added_in_the_right_phases() {
        let mut a = table("t", vec![col("id", "integer", false)]);
        let mut b = a.clone();
        a.constraints = vec![con("t_chk", "check", "CHECK ((id > 0))"), con("t_fk", "foreign", "FOREIGN KEY (id) REFERENCES u(id) ON DELETE CASCADE")];
        b.constraints = vec![con("t_chk", "check", "CHECK ((id > 1))"), con("t_fk", "foreign", "FOREIGN KEY (id) REFERENCES u(id)"), con("t_old", "unique", "UNIQUE (id)")];
        let (changes, _) = diff(&snap(vec![a]), &snap(vec![b]), "s");
        let drops: Vec<&Change> = changes.iter().filter(|c| c.kind == "constraint" && c.action == "drop").collect();
        assert_eq!(drops.len(), 3);
        let adds: Vec<&Change> = changes.iter().filter(|c| c.kind == "constraint" && c.action == "create").collect();
        assert_eq!(adds.len(), 2);
        assert!(drops.iter().all(|d| adds.iter().all(|a| d.order < a.order)));
        assert!(find(&changes, "constraint", "drop", "t_old").destructive);
        assert!(!drops.iter().find(|d| d.object == "t_chk").unwrap().destructive);
        assert_eq!(drops.iter().find(|d| d.object == "t_fk").unwrap().phase, P_DROP_FK);
    }

    #[test]
    fn removed_tables_are_dropped_children_first() {
        let parent = table("parent", vec![col("id", "integer", false)]);
        let mut child = table("child", vec![col("pid", "integer", false)]);
        child.constraints = vec![con("child_fk", "foreign", "FOREIGN KEY (pid) REFERENCES parent(id)")];
        let (changes, _) = diff(&snap(vec![]), &snap(vec![parent, child]), "s");
        let drops: Vec<&str> = changes.iter().filter(|c| c.kind == "table" && c.action == "drop").map(|c| c.object.as_str()).collect();
        assert_eq!(drops, ["child", "parent"]);
        assert!(changes.iter().all(|c| c.destructive));
    }

    #[test]
    fn views_functions_and_types_are_compared() {
        let mut a = Snapshot { schema: "s".into(), ..Snapshot::default() };
        let mut b = a.clone();
        let v = |n: &str, d: &str| ViewSnap { name: n.into(), materialized: false, definition: d.into() };
        a.views.insert("base".into(), v("base", "SELECT 1 AS x"));
        a.views.insert("top".into(), v("top", "SELECT x FROM base"));
        a.views.insert("same".into(), v("same", "SELECT 2"));
        b.views.insert("same".into(), v("same", "SELECT 2"));
        a.views.insert("changed".into(), v("changed", "SELECT 3"));
        b.views.insert("changed".into(), v("changed", "SELECT 4"));
        b.views.insert("gone".into(), v("gone", "SELECT 5"));
        let f = |d: &str| FuncSnap { name: "f".into(), args: "integer".into(), procedure: false, definition: d.into() };
        a.functions.insert("f(integer)".into(), f("CREATE OR REPLACE FUNCTION f(integer) ... v2"));
        b.functions.insert("f(integer)".into(), f("CREATE OR REPLACE FUNCTION f(integer) ... v1"));
        a.types.insert("mood".into(), TypeSnap { name: "mood".into(), kind: "enum".into(), ddl: "x".into(), labels: vec!["a".into(), "b".into(), "c".into()] });
        b.types.insert("mood".into(), TypeSnap { name: "mood".into(), kind: "enum".into(), ddl: "y".into(), labels: vec!["a".into(), "z".into()] });
        let (changes, identical) = diff(&a, &b, "dest");
        assert_eq!(identical, 1);
        assert!(find(&changes, "view", "create", "base").order < find(&changes, "view", "create", "top").order);
        // una vista modificada que usa otra modificada o nueva va después de ella
        a.views.insert("uses_changed".into(), v("uses_changed", "SELECT * FROM changed"));
        let (changes, _) = diff(&a, &b, "dest");
        assert!(find(&changes, "view", "alter", "changed").order < find(&changes, "view", "create", "uses_changed").order);
        // el borrado de una vista materializada que se recrea va antes de su creación
        a.views.insert("mv".into(), ViewSnap { name: "mv".into(), materialized: true, definition: "SELECT 1".into() });
        b.views.insert("mv".into(), ViewSnap { name: "mv".into(), materialized: true, definition: "SELECT 2".into() });
        let (changes, _) = diff(&a, &b, "dest");
        assert!(find(&changes, "view", "drop", "mv").order < find(&changes, "view", "create", "mv").order);
        assert_eq!(find(&changes, "view", "alter", "changed").warning.as_deref(), Some("view_replace"));
        assert!(find(&changes, "view", "drop", "gone").destructive);
        assert_eq!(find(&changes, "function", "alter", "f(integer)").warning.as_deref(), Some("function_replace"));
        let add = find(&changes, "type", "alter", "mood");
        assert_eq!(add.statements, vec!["ALTER TYPE \"dest\".\"mood\" ADD VALUE IF NOT EXISTS 'b';", "ALTER TYPE \"dest\".\"mood\" ADD VALUE IF NOT EXISTS 'c';"]);
        assert_eq!(find(&changes, "type", "manual", "mood").detail.as_deref(), Some("z"));
        let manual = find(&changes, "type", "manual", "mood");
        assert!(manual.statements.is_empty());
        assert_eq!(manual.warning.as_deref(), Some("manual_enum_remove"));
    }

    #[test]
    fn indexes_and_triggers_are_matched_by_name_and_definition() {
        let idx = |n: &str, d: &str| IndexInfo { name: n.into(), definition: d.into(), unique: false, primary: false, valid: true, size_bytes: 0, backs_constraint: false };
        let trg = |n: &str, d: &str, e: bool| TriggerInfo { name: n.into(), definition: d.into(), enabled: e };
        let mut a = table("t", vec![col("id", "integer", false)]);
        let mut b = a.clone();
        a.indexes = vec![idx("i_new", "CREATE INDEX i_new ON t (id)"), idx("i_chg", "CREATE INDEX i_chg ON t (id, id)")];
        b.indexes = vec![idx("i_chg", "CREATE INDEX i_chg ON t (id)"), idx("i_old", "CREATE INDEX i_old ON t (id)")];
        a.triggers = vec![trg("tg_off", "CREATE TRIGGER tg_off ...", false)];
        b.triggers = vec![trg("tg_off", "CREATE TRIGGER tg_off ...", true), trg("tg_old", "CREATE TRIGGER tg_old ...", true)];
        let (changes, _) = diff(&snap(vec![a]), &snap(vec![b]), "s");
        assert_eq!(find(&changes, "index", "create", "i_new").statements[0], "CREATE INDEX i_new ON t (id);");
        assert!(find(&changes, "index", "drop", "i_chg").order < find(&changes, "index", "create", "i_chg").order);
        assert!(find(&changes, "index", "drop", "i_old").destructive);
        assert!(find(&changes, "trigger", "alter", "tg_off").statements[0].contains("DISABLE TRIGGER"));
        assert!(find(&changes, "trigger", "drop", "tg_old").destructive);
    }

    #[test]
    fn changes_come_out_in_phase_order_with_sequential_numbers() {
        let a = snap(vec![table("n", vec![col("id", "integer", false)])]);
        let b = snap(vec![table("gone", vec![col("id", "integer", false)])]);
        let (changes, _) = diff(&a, &b, "s");
        assert!(changes.windows(2).all(|w| w[0].phase <= w[1].phase));
        assert!(changes.iter().enumerate().all(|(i, c)| c.order == i as u32));
        let ids: BTreeSet<&str> = changes.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids.len(), changes.len());
    }
}

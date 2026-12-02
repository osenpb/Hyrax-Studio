//! Adaptador de SQLite de la familia relacional (`docs/MULTI-ENGINE.md`, paso 4).
//!
//! SQLite no tiene servidor: la «conexión» es un archivo abierto con el motor que va dentro de la aplicación
//! (`rusqlite` con SQLite incluido), así que no depende de nada instalado en el equipo. Diferencias con PostgreSQL:
//! un solo esquema (`main`), tipos por afinidad, el catálogo sale de `sqlite_master` y de los `PRAGMA`, el solo
//! lectura es `PRAGMA query_only` (lo aplica el motor, no solo la aplicación) y se cancela con un asa de
//! interrupción en vez de un token.
//!
//! Seguridad del archivo: se abre solo si ya existe (un error de escritura no crea archivos vacíos), no se admiten
//! URI, `ATTACH`/`DETACH` están prohibidos (abrirían o crearían otros archivos), `VACUUM INTO` también (escribe un
//! archivo en cualquier ruta), no se carga ninguna extensión nativa y `trusted_schema` está apagado para que un
//! archivo ajeno no pueda ejecutar funciones peligrosas desde vistas o disparadores.

use std::any::Any;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use fallible_iterator::FallibleIterator;
use rusqlite::config::DbConfig;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::limits::Limit;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, InterruptHandle, OpenFlags};

use crate::db::{self, COUNT_CAP, COUNT_TIMEOUT_MS, TABLE_TIMEOUT_MS, WRITE_WINDOW_SECS};
use crate::edit::{self, ApplyResult, ChangeKind, ChangeSet};
use crate::er::ErGraph;
use crate::export;
use crate::import;
use crate::models::{
    ColumnFilter, ColumnInfo, CompletionTable, ConnectionProfile, ConstraintInfo, ExportFormat, ForeignKey, ImportResult,
    IndexInfo, ObjectRef, QueryOutput, RelationInfo, ResultSet, SchemaInfo, SortKey, StructColumn, TablePage, TableStats,
    TableStructure, TriggerInfo,
};
use crate::relational::{Dialect, RelationalEngine, TableRef};
use crate::review::Finding;
use crate::schema_diff::Comparison;
use crate::sessions::Engine;
use crate::tablecmp::TableDiff;

/// El único esquema de un archivo SQLite que Hyrax muestra.
pub const MAIN: &str = "main";

const NOT_YET: &str = "Esta herramienta todavía no está disponible para SQLite.";
const READ_ONLY_MESSAGE: &str = "La sesión está en modo solo lectura. Habilita la escritura para hacer cambios.";

// --- Dialecto -------------------------------------------------------------------------------------

/// SQLite: identificadores con comillas dobles, literales con comillas simples y parámetros numerados `?n`.
pub struct SqliteDialect;

impl Dialect for SqliteDialect {
    fn quote_ident(&self, name: &str) -> String {
        format!("\"{}\"", name.replace('"', "\"\""))
    }

    fn quote_literal(&self, value: &str) -> String {
        format!("'{}'", value.replace('\'', "''"))
    }

    fn text_match(&self, column: &str, pattern: &str) -> String {
        // LIKE no distingue mayúsculas en ASCII, y la barra invertida de los comodines hay que declararla.
        format!("CAST({column} AS TEXT) LIKE {pattern} ESCAPE '\\'")
    }

    fn bind(&self, n: usize, _data_type: &str) -> String {
        format!("?{n}")
    }

    fn display_value(&self, value: Option<&str>, _data_type: &str) -> String {
        value.map_or_else(|| "NULL".to_string(), |v| self.quote_literal(v))
    }

    fn same_as(&self, column: &str, n: usize, _data_type: &str) -> String {
        // Se compara el texto con que se mostró la celda y, si no coincide, el valor mismo: así un entero guardado en
        // una columna sin tipo («5») y un real («5.0») se reconocen aunque el texto no sea idéntico.
        format!("(CAST({column} AS TEXT) IS ?{n} OR {column} IS ?{n})")
    }

    fn display_same_as(&self, column: &str, value: Option<&str>, data_type: &str) -> String {
        format!("{column} IS {}", self.display_value(value, data_type))
    }
}

pub static SQLITE: SqliteDialect = SqliteDialect;

// --- Sesión ---------------------------------------------------------------------------------------

pub struct SqliteSession {
    conn: Arc<Mutex<Connection>>,
    interrupt: InterruptHandle,
    file_name: String,
    production: bool,
    read_only: AtomicBool,
    /// El archivo no admite escritura en el disco: el modo de escritura no se puede habilitar.
    file_is_read_only: bool,
    write_since: Mutex<Option<Instant>>,
    write_window: Duration,
    /// Verdadero mientras corre SQL escrito por la persona (el autorizador solo lo vigila entonces).
    user_sql: Arc<AtomicBool>,
    timed_out: Arc<AtomicBool>,
}

impl Engine for SqliteSession {
    fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync> {
        self
    }
}

/// Con SQL de la persona: ni abrir otros archivos ni apagar el solo lectura.
fn authorize(user_sql: &AtomicBool, ctx: AuthContext<'_>) -> Authorization {
    if !user_sql.load(Ordering::SeqCst) {
        return Authorization::Allow;
    }
    match ctx.action {
        AuthAction::Attach { .. } | AuthAction::Detach { .. } => Authorization::Deny,
        AuthAction::Pragma { pragma_name, pragma_value: Some(_) }
            if ["query_only", "writable_schema", "trusted_schema", "load_extension"]
                .iter()
                .any(|p| pragma_name.eq_ignore_ascii_case(p)) =>
        {
            Authorization::Deny
        }
        _ => Authorization::Allow,
    }
}

/// Mensaje legible de un error de SQLite; `timed_out` distingue el límite de tiempo de una cancelación.
fn describe(e: &rusqlite::Error, timed_out: bool) -> String {
    if let rusqlite::Error::SqliteFailure(failure, message) = e {
        if failure.code == rusqlite::ErrorCode::OperationInterrupted {
            return if timed_out {
                "Tiempo de espera agotado: la consulta superó el límite configurado.".to_string()
            } else {
                "Consulta cancelada.".to_string()
            };
        }
        let text = message.clone().unwrap_or_else(|| failure.to_string());
        if text.contains("readonly database") {
            return READ_ONLY_MESSAGE.to_string();
        }
        if text.contains("not authorized") {
            return "SQLite: esta sentencia no está permitida en Hyrax (ATTACH, DETACH o cambiar el modo de solo lectura)."
                .to_string();
        }
        if text.contains("file is not a database") || text.contains("file is encrypted") {
            return "El archivo no es una base de datos SQLite válida (o está cifrado).".to_string();
        }
        return format!("Error de SQLite: {text}");
    }
    format!("Error de SQLite: {e}")
}

fn err(e: rusqlite::Error) -> String {
    describe(&e, false)
}

/// Comprobación previa de la ruta: absoluta, existente y un archivo. Así nunca se interpreta como URI ni se crea nada.
fn check_path(raw: &str) -> Result<PathBuf, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("Elige el archivo de la base de datos SQLite.".to_string());
    }
    if raw.contains('\0') {
        return Err("La ruta contiene un carácter no válido.".to_string());
    }
    let path = Path::new(raw);
    if !path.is_absolute() {
        return Err("La ruta del archivo SQLite debe ser absoluta.".to_string());
    }
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => Ok(path.to_path_buf()),
        Ok(_) => Err("La ruta es una carpeta, no un archivo SQLite.".to_string()),
        Err(_) => Err("El archivo SQLite no existe. Hyrax no crea bases de datos nuevas.".to_string()),
    }
}

/// Abre el archivo y devuelve la sesión y la versión del motor.
pub fn connect(profile: &ConnectionProfile) -> Result<(SqliteSession, String), String> {
    let path = check_path(&profile.sqlite.path)?;
    let base = OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let (mut conn, file_is_read_only) = match Connection::open_with_flags(&path, base | OpenFlags::SQLITE_OPEN_READ_WRITE) {
        Ok(conn) => (conn, false),
        Err(_) => match Connection::open_with_flags(&path, base | OpenFlags::SQLITE_OPEN_READ_ONLY) {
            Ok(conn) => (conn, true),
            Err(e) => return Err(err(e)),
        },
    };
    // SQLite abre en solo lectura, sin avisar, un archivo protegido contra escritura aunque se pida lectura y escritura.
    let file_is_read_only = file_is_read_only || conn.is_readonly("main").map_err(err)?;
    conn.busy_timeout(Duration::from_secs(5)).map_err(err)?;
    // Sin esto, un nombre entre comillas dobles que no existe se toma por un texto y un error de escritura pasa
    // desapercibido (`WHERE "no_existe" = 'x'` no fallaría).
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DQS_DML, false).map_err(err)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DQS_DDL, false).map_err(err)?;
    conn.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0).map_err(err)?;
    conn.pragma_update(None, "trusted_schema", false).map_err(err)?;
    let user_sql = Arc::new(AtomicBool::new(false));
    let guard = user_sql.clone();
    conn.authorizer(Some(move |ctx: AuthContext<'_>| authorize(&guard, ctx))).map_err(err)?;
    // Un archivo que no es SQLite falla aquí y no más tarde, con un mensaje claro.
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0)).map_err(err)?;
    let version: String = conn.query_row("SELECT sqlite_version()", [], |r| r.get(0)).map_err(err)?;

    let read_only = profile.read_only || file_is_read_only;
    conn.pragma_update(None, "query_only", read_only).map_err(err)?;

    let file_name = path.file_name().map_or_else(|| MAIN.to_string(), |n| n.to_string_lossy().into_owned());
    let session = SqliteSession {
        interrupt: conn.get_interrupt_handle(),
        conn: Arc::new(Mutex::new(conn)),
        file_name,
        production: profile.production,
        read_only: AtomicBool::new(read_only),
        file_is_read_only,
        write_since: Mutex::new(None),
        write_window: Duration::from_secs(WRITE_WINDOW_SECS),
        user_sql,
        timed_out: Arc::new(AtomicBool::new(false)),
    };
    Ok((session, format!("SQLite {version}")))
}

/// Abre el archivo del perfil sin bloquear el ejecutor (abrir y validar toca el disco).
pub async fn open(profile: ConnectionProfile) -> Result<(SqliteSession, String), String> {
    tokio::task::spawn_blocking(move || connect(&profile))
        .await
        .map_err(|e| format!("La tarea de SQLite terminó de forma inesperada: {e}"))?
}

/// Prueba la conexión: abre el archivo, lee la versión y lo cierra.
pub async fn test(profile: ConnectionProfile) -> Result<String, String> {
    open(profile).await.map(|(_, version)| version)
}

/// Deja el perfil como lo espera el resto de la aplicación: el archivo es la única base y no hay servidor, usuario,
/// contraseña, TLS ni túnel. Así nada de eso se guarda ni se muestra por error.
pub fn normalize(profile: &mut ConnectionProfile) {
    profile.sqlite.path = profile.sqlite.path.trim().to_string();
    profile.database = Path::new(&profile.sqlite.path)
        .file_name()
        .map_or_else(|| MAIN.to_string(), |n| n.to_string_lossy().into_owned());
    profile.host.clear();
    profile.port = 0;
    profile.user.clear();
    profile.password.clear();
    profile.ssl_mode = Default::default();
    profile.ca_cert_path = None;
    profile.ssh = Default::default();
}

impl SqliteSession {
    /// Ejecuta trabajo de SQLite (que es síncrono) fuera del hilo del ejecutor, con la conexión en exclusiva.
    async fn blocking<T, F>(&self, work: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T, String> + Send + 'static,
    {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            work(&mut conn)
        })
        .await
        .map_err(|e| format!("La tarea de SQLite terminó de forma inesperada: {e}"))?
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only.load(Ordering::SeqCst)
    }

    /// Vuelve a solo lectura cuando se acabó la ventana de escritura (igual que en PostgreSQL).
    pub async fn enforce_write_window(&self) {
        let since = *self.write_since.lock().unwrap();
        if db::window_expired(since, Instant::now(), self.write_window) {
            let _ = self.set_mode(true).await;
        }
    }

    async fn set_mode(&self, read_only: bool) -> Result<bool, String> {
        if !read_only && self.file_is_read_only {
            return Err("El archivo es de solo lectura en el disco: no se puede habilitar la escritura.".to_string());
        }
        let actual = self
            .blocking(move |conn| {
                conn.pragma_update(None, "query_only", read_only).map_err(err)?;
                conn.query_row("PRAGMA query_only", [], |r| r.get::<_, bool>(0)).map_err(err)
            })
            .await?;
        self.read_only.store(actual, Ordering::SeqCst);
        *self.write_since.lock().unwrap() = if actual { None } else { Some(Instant::now()) };
        Ok(actual)
    }

    /// Corre SQL de la persona con el autorizador activo y un límite de tiempo.
    async fn run_user_sql<T, F>(&self, timeout_ms: u64, work: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T, rusqlite::Error> + Send + 'static,
    {
        let timeout_ms = db::effective_timeout_for(self.production, timeout_ms);
        let user_sql = self.user_sql.clone();
        let timed_out = self.timed_out.clone();
        timed_out.store(false, Ordering::SeqCst);
        self.blocking(move |conn| {
            let deadline = (timeout_ms > 0).then(|| Instant::now() + Duration::from_millis(timeout_ms));
            let flag = timed_out.clone();
            conn.progress_handler(
                1000,
                Some(move || {
                    let expired = deadline.is_some_and(|d| Instant::now() >= d);
                    if expired {
                        flag.store(true, Ordering::SeqCst);
                    }
                    expired
                }),
            )
            .map_err(err)?;
            user_sql.store(true, Ordering::SeqCst);
            let outcome = work(conn);
            user_sql.store(false, Ordering::SeqCst);
            let _ = conn.progress_handler(0, None::<fn() -> bool>);
            outcome.map_err(|e| describe(&e, timed_out.load(Ordering::SeqCst)))
        })
        .await
    }
}

// --- Valores --------------------------------------------------------------------------------------

fn real_text(f: f64) -> String {
    if f.is_infinite() {
        return if f > 0.0 { "Inf" } else { "-Inf" }.to_string();
    }
    if f.fract() == 0.0 && f.abs() < 1e15 {
        format!("{f:.1}")
    } else {
        format!("{f}")
    }
}

/// El texto con que se muestra una celda; los BLOB no se vuelcan, solo se indica su tamaño.
fn cell(value: ValueRef<'_>) -> Option<String> {
    match value {
        ValueRef::Null => None,
        ValueRef::Integer(i) => Some(i.to_string()),
        ValueRef::Real(f) => Some(real_text(f)),
        ValueRef::Text(t) => Some(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => Some(format!("[BLOB {} bytes]", b.len())),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

/// Sentencias de `sql` (cada una puede devolver filas o solo afectar filas).
fn run_statements(conn: &Connection, sql: &str, limit: usize) -> Result<Vec<ResultSet>, rusqlite::Error> {
    let mut batch = rusqlite::Batch::new(conn, sql);
    let mut results = Vec::new();
    while let Some(mut stmt) = batch.next()? {
        let width = stmt.column_count();
        if width == 0 {
            let affected = stmt.execute([])?;
            results.push(ResultSet { affected: Some(affected as u64), ..ResultSet::default() });
            continue;
        }
        let mut set = ResultSet {
            columns: stmt.column_names().map(str::to_string).collect(),
            ..ResultSet::default()
        };
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            set.total_rows += 1;
            if set.rows.len() < limit {
                let mut values = Vec::with_capacity(width);
                for i in 0..width {
                    values.push(cell(row.get_ref(i)?));
                }
                set.rows.push(values);
            } else {
                set.truncated = true;
            }
            if set.total_rows >= COUNT_CAP {
                set.truncated = true;
                set.total_is_lower_bound = true;
                break;
            }
        }
        results.push(set);
    }
    Ok(results)
}

/// `VACUUM INTO` escribe un archivo nuevo en cualquier ruta, aunque la base esté en solo lectura.
fn check_sql(sql: &str) -> Result<(), String> {
    for statement in crate::sqlscan::statements(sql) {
        let lower = statement.to_lowercase();
        let mut words = lower.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty());
        if words.next() == Some("vacuum") && words.any(|w| w == "into") {
            return Err("VACUUM INTO escribe un archivo nuevo y no está permitido en Hyrax. Usa Exportar.".to_string());
        }
    }
    Ok(())
}

// --- Catálogo -------------------------------------------------------------------------------------

fn check_schema(schema: &str) -> Result<(), String> {
    if schema.eq_ignore_ascii_case(MAIN) {
        Ok(())
    } else {
        Err(format!("SQLite solo tiene el esquema \"{MAIN}\"."))
    }
}

fn is_internal(name: &str) -> bool {
    name.to_lowercase().starts_with("sqlite_")
}

fn relations(conn: &Connection) -> Result<Vec<RelationInfo>, String> {
    let mut stmt = conn
        .prepare("SELECT name, type FROM sqlite_master WHERE type IN ('table','view') AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY name")
        .map_err(err)?;
    let rows = stmt
        .query_map([], |r| Ok(RelationInfo { name: r.get(0)?, kind: r.get(1)? }))
        .map_err(err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(err)?;
    Ok(rows)
}

/// Columnas con su tipo declarado; las generadas se incluyen y las ocultas de tablas virtuales no.
fn table_columns(conn: &Connection, table: &str) -> Result<Vec<(StructColumn, i64)>, String> {
    let mut stmt = conn
        .prepare("SELECT name, type, \"notnull\", dflt_value, pk, hidden FROM pragma_table_xinfo(?1) WHERE hidden IN (0, 2, 3) ORDER BY cid")
        .map_err(err)?;
    let rows = stmt
        .query_map([table], |r| {
            let pk: i64 = r.get(4)?;
            let hidden: i64 = r.get(5)?;
            Ok((
                StructColumn {
                    name: r.get(0)?,
                    data_type: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    nullable: r.get::<_, i64>(2)? == 0 && pk == 0,
                    default: r.get(3)?,
                    is_primary_key: pk > 0,
                    identity: None,
                    generated: hidden >= 2,
                    collation: None,
                    comment: None,
                },
                pk,
            ))
        })
        .map_err(err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(err)?;
    Ok(rows)
}

fn column_infos(conn: &Connection, table: &str) -> Result<Vec<ColumnInfo>, String> {
    let columns = table_columns(conn, table)?;
    if columns.is_empty() {
        return Err("La tabla no existe.".to_string());
    }
    Ok(columns
        .into_iter()
        .map(|(c, _)| ColumnInfo {
            name: c.name,
            data_type: c.data_type,
            nullable: c.nullable,
            default: c.default,
            is_primary_key: c.is_primary_key,
        })
        .collect())
}

fn object_kind(conn: &Connection, name: &str) -> Result<Option<String>, String> {
    match conn.query_row("SELECT type FROM sqlite_master WHERE name = ?1 AND type IN ('table','view')", [name], |r| {
        r.get::<_, String>(0)
    }) {
        Ok(kind) => Ok(Some(kind)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(err(e)),
    }
}

fn foreign_keys_of(conn: &Connection, table: &str) -> Result<Vec<ForeignKey>, String> {
    let mut stmt = conn
        .prepare("SELECT id, seq, \"table\", \"from\", \"to\", on_update, on_delete FROM pragma_foreign_key_list(?1) ORDER BY id, seq")
        .map_err(err)?;
    type Row = (i64, String, String, Option<String>, String, String);
    let rows: Vec<Row> = stmt
        .query_map([table], |r| Ok((r.get(0)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))
        .map_err(err)?
        .collect::<Result<_, _>>()
        .map_err(err)?;
    let mut grouped: BTreeMap<i64, ForeignKey> = BTreeMap::new();
    for (id, ref_table, from, to, on_update, on_delete) in rows {
        let fk = grouped.entry(id).or_insert_with(|| ForeignKey {
            name: format!("fk_{table}_{id}"),
            schema: MAIN.to_string(),
            table: table.to_string(),
            columns: Vec::new(),
            ref_schema: MAIN.to_string(),
            ref_table,
            ref_columns: Vec::new(),
            on_update,
            on_delete,
        });
        fk.columns.push(from);
        if let Some(to) = to {
            fk.ref_columns.push(to);
        }
    }
    let mut keys: Vec<ForeignKey> = grouped.into_values().collect();
    // Sin columnas destino, la clave apunta a la clave primaria de la tabla referida.
    for fk in keys.iter_mut().filter(|fk| fk.ref_columns.is_empty()) {
        let mut pk: Vec<(i64, String)> = table_columns(conn, &fk.ref_table)?
            .into_iter()
            .filter(|(_, pos)| *pos > 0)
            .map(|(c, pos)| (pos, c.name))
            .collect();
        pk.sort();
        fk.ref_columns = pk.into_iter().map(|(_, name)| name).collect();
    }
    Ok(keys)
}

fn all_foreign_keys(conn: &Connection) -> Result<Vec<ForeignKey>, String> {
    let mut all = Vec::new();
    for rel in relations(conn)?.into_iter().filter(|r| r.kind == "table") {
        all.extend(foreign_keys_of(conn, &rel.name)?);
    }
    Ok(all)
}

fn index_columns(conn: &Connection, index: &str) -> Result<Vec<String>, String> {
    let mut stmt = conn.prepare("SELECT name FROM pragma_index_info(?1) ORDER BY seqno").map_err(err)?;
    let names = stmt
        .query_map([index], |r| r.get::<_, Option<String>>(0))
        .map_err(err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(err)?;
    Ok(names.into_iter().map(|n| n.unwrap_or_else(|| "(expr)".to_string())).collect())
}

/// Bytes que ocupa un objeto, si la tabla virtual `dbstat` lo permite.
fn bytes_of(conn: &Connection, name: &str) -> Option<i64> {
    conn.query_row("SELECT sum(pgsize) FROM dbstat WHERE name = ?1", [name], |r| r.get::<_, Option<i64>>(0)).ok().flatten()
}

fn structure(conn: &Connection, table: &str) -> Result<TableStructure, String> {
    let kind = object_kind(conn, table)?.ok_or_else(|| "La tabla no existe.".to_string())?;
    let columns: Vec<StructColumn> = table_columns(conn, table)?.into_iter().map(|(c, _)| c).collect();

    let quoted = SQLITE.quote_ident(table);
    let mut index_list = conn
        .prepare("SELECT name, \"unique\", origin, partial FROM pragma_index_list(?1)")
        .map_err(err)?;
    let listed: Vec<(String, bool, String, bool)> = index_list
        .query_map([table], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0, r.get(2)?, r.get::<_, i64>(3)? != 0)))
        .map_err(err)?
        .collect::<Result<_, _>>()
        .map_err(err)?;

    let mut indexes = Vec::new();
    let mut constraints = Vec::new();
    let pk_columns: Vec<String> = {
        let mut keyed: Vec<(i64, String)> = table_columns(conn, table)?
            .into_iter()
            .filter(|(_, pos)| *pos > 0)
            .map(|(c, pos)| (pos, c.name))
            .collect();
        keyed.sort();
        keyed.into_iter().map(|(_, n)| n).collect()
    };
    if !pk_columns.is_empty() {
        constraints.push(ConstraintInfo {
            name: "PRIMARY KEY".to_string(),
            kind: "primary".to_string(),
            definition: format!("PRIMARY KEY ({})", pk_columns.join(", ")),
            validated: true,
        });
    }
    for (name, unique, origin, partial) in &listed {
        let cols = index_columns(conn, name)?.join(", ");
        let created: Option<String> =
            conn.query_row("SELECT sql FROM sqlite_master WHERE type = 'index' AND name = ?1", [name], |r| r.get(0)).ok().flatten();
        let definition = created.unwrap_or_else(|| match origin.as_str() {
            "pk" => format!("PRIMARY KEY ({cols})"),
            _ => format!("UNIQUE ({cols})"),
        });
        indexes.push(IndexInfo {
            name: name.clone(),
            definition,
            unique: *unique,
            primary: origin == "pk",
            valid: true,
            size_bytes: bytes_of(conn, name).unwrap_or(0),
            backs_constraint: origin != "c",
        });
        if origin == "u" && !partial {
            constraints.push(ConstraintInfo {
                name: name.clone(),
                kind: "unique".to_string(),
                definition: format!("UNIQUE ({cols})"),
                validated: true,
            });
        }
    }

    let foreign_keys = foreign_keys_of(conn, table)?;
    for fk in &foreign_keys {
        constraints.push(ConstraintInfo {
            name: fk.name.clone(),
            kind: "foreign".to_string(),
            definition: format!(
                "FOREIGN KEY ({}) REFERENCES {} ({})",
                fk.columns.join(", "),
                SQLITE.quote_ident(&fk.ref_table),
                fk.ref_columns.join(", ")
            ),
            validated: true,
        });
    }
    let referenced_by: Vec<ForeignKey> =
        all_foreign_keys(conn)?.into_iter().filter(|fk| fk.ref_table.eq_ignore_ascii_case(table)).collect();

    let mut trigger_stmt = conn
        .prepare("SELECT name, sql FROM sqlite_master WHERE type = 'trigger' AND tbl_name = ?1 ORDER BY name")
        .map_err(err)?;
    let triggers = trigger_stmt
        .query_map([table], |r| Ok(TriggerInfo { name: r.get(0)?, definition: r.get::<_, Option<String>>(1)?.unwrap_or_default(), enabled: true }))
        .map_err(err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(err)?;

    let table_bytes = bytes_of(conn, table);
    let index_bytes: i64 = indexes.iter().map(|i| i.size_bytes).sum();
    let _ = quoted;
    Ok(TableStructure {
        kind,
        comment: None,
        columns,
        indexes,
        constraints,
        foreign_keys,
        referenced_by,
        triggers,
        stats: TableStats {
            total_bytes: table_bytes.map(|t| t + index_bytes),
            table_bytes,
            index_bytes: table_bytes.map(|_| index_bytes),
            ..TableStats::default()
        },
    })
}

// --- Exportar -------------------------------------------------------------------------------------

fn json_cell(value: ValueRef<'_>) -> String {
    match value {
        ValueRef::Null => "null".to_string(),
        ValueRef::Integer(i) => i.to_string(),
        ValueRef::Real(f) if f.is_finite() => serde_json::Number::from_f64(f).map_or_else(|| "null".to_string(), |n| n.to_string()),
        ValueRef::Real(f) => serde_json::Value::String(real_text(f)).to_string(),
        ValueRef::Text(t) => serde_json::Value::String(String::from_utf8_lossy(t).into_owned()).to_string(),
        ValueRef::Blob(b) => serde_json::Value::String(hex(b)).to_string(),
    }
}

fn sql_cell(value: ValueRef<'_>) -> String {
    match value {
        ValueRef::Null => "NULL".to_string(),
        ValueRef::Integer(i) => i.to_string(),
        ValueRef::Real(f) if f.is_finite() => real_text(f),
        ValueRef::Real(_) => "NULL".to_string(),
        ValueRef::Text(t) => SQLITE.quote_literal(&String::from_utf8_lossy(t)),
        ValueRef::Blob(b) => format!("X'{}'", hex(b)),
    }
}

fn write_query(conn: &Connection, sql: &str, format: ExportFormat, path: &Path, label: &str) -> Result<u64, String> {
    let io = |e: std::io::Error| format!("No se pudo escribir el archivo: {e}");
    let mut stmt = conn.prepare(sql).map_err(err)?;
    let columns: Vec<String> = stmt.column_names().map(str::to_string).collect();
    if columns.is_empty() {
        return Err("La sentencia no devuelve filas, no hay nada que exportar.".to_string());
    }
    let file = std::fs::File::create(path).map_err(|e| format!("No se pudo crear el archivo: {e}"))?;
    let mut out = std::io::BufWriter::new(file);
    let written = (|| -> Result<u64, String> {
        let insert_prefix = format!(
            "INSERT INTO {label} ({}) VALUES (",
            columns.iter().map(|c| SQLITE.quote_ident(c)).collect::<Vec<_>>().join(", ")
        );
        match format {
            ExportFormat::Csv => {
                out.write_all(b"\xEF\xBB\xBF").map_err(io)?;
                let header = columns.iter().map(|c| export::csv_field(Some(c))).collect::<Vec<_>>().join(",");
                out.write_all(format!("{header}\r\n").as_bytes()).map_err(io)?;
            }
            ExportFormat::Json => out.write_all(b"[").map_err(io)?,
            ExportFormat::Sql => {}
        }
        let mut rows = stmt.query([]).map_err(err)?;
        let mut count: u64 = 0;
        while let Some(row) = rows.next().map_err(err)? {
            let line = match format {
                ExportFormat::Csv => {
                    let mut fields = Vec::with_capacity(columns.len());
                    for i in 0..columns.len() {
                        fields.push(export::csv_field(cell(row.get_ref(i).map_err(err)?).as_deref()));
                    }
                    format!("{}\r\n", fields.join(","))
                }
                ExportFormat::Json => {
                    let mut fields = Vec::with_capacity(columns.len());
                    for (i, name) in columns.iter().enumerate() {
                        fields.push(format!("{}:{}", serde_json::Value::String(name.clone()), json_cell(row.get_ref(i).map_err(err)?)));
                    }
                    format!("{}\n  {{{}}}", if count == 0 { "" } else { "," }, fields.join(","))
                }
                ExportFormat::Sql => {
                    let mut values = Vec::with_capacity(columns.len());
                    for i in 0..columns.len() {
                        values.push(sql_cell(row.get_ref(i).map_err(err)?));
                    }
                    format!("{insert_prefix}{});\n", values.join(", "))
                }
            };
            out.write_all(line.as_bytes()).map_err(io)?;
            count += 1;
        }
        if format == ExportFormat::Json {
            out.write_all(if count == 0 { b"]\n" as &[u8] } else { b"\n]\n" }).map_err(io)?;
        }
        out.flush().map_err(io)?;
        Ok(count)
    })();
    if written.is_err() {
        drop(out);
        let _ = std::fs::remove_file(path);
    }
    written
}

// --- Contrato relacional --------------------------------------------------------------------------

#[async_trait]
impl RelationalEngine for SqliteSession {
    fn dialect(&self) -> &dyn Dialect {
        &SQLITE
    }

    fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync> {
        self
    }

    fn is_production(&self) -> bool {
        self.production
    }

    fn database_name(&self) -> &str {
        &self.file_name
    }

    async fn cancel(&self) -> Result<(), String> {
        self.interrupt.interrupt();
        Ok(())
    }

    async fn set_read_only(&self, enabled: bool) -> Result<bool, String> {
        self.set_mode(enabled).await
    }

    async fn list_databases(&self) -> Result<Vec<String>, String> {
        Ok(vec![self.file_name.clone()])
    }

    async fn list_schemas(&self) -> Result<Vec<SchemaInfo>, String> {
        Ok(vec![SchemaInfo { name: MAIN.to_string(), is_system: false }])
    }

    async fn list_relations(&self, schema: &str) -> Result<Vec<RelationInfo>, String> {
        check_schema(schema)?;
        self.blocking(|conn| relations(conn)).await
    }

    async fn columns(&self, schema: &str, table: &str) -> Result<Vec<ColumnInfo>, String> {
        check_schema(schema)?;
        let table = table.to_string();
        self.blocking(move |conn| column_infos(conn, &table)).await
    }

    async fn completion_schema(&self) -> Result<Vec<CompletionTable>, String> {
        self.blocking(|conn| {
            let mut tables = Vec::new();
            for rel in relations(conn)?.into_iter().take(3000) {
                let columns = table_columns(conn, &rel.name)?.into_iter().map(|(c, _)| c.name).collect();
                tables.push(CompletionTable { schema: MAIN.to_string(), table: rel.name, columns });
            }
            Ok(tables)
        })
        .await
    }

    async fn search_objects(&self) -> Result<Vec<ObjectRef>, String> {
        self.blocking(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT name, type, tbl_name FROM sqlite_master \
                     WHERE type IN ('table','view','index','trigger') AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' \
                     ORDER BY type, name",
                )
                .map_err(err)?;
            let objects = stmt
                .query_map([], |r| {
                    let kind: String = r.get(1)?;
                    let owner: String = r.get(2)?;
                    let name: String = r.get(0)?;
                    let detail = (kind == "index" || kind == "trigger").then_some(owner);
                    Ok(ObjectRef { schema: MAIN.to_string(), name, kind, detail, oid: 0 })
                })
                .map_err(err)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(err)?;
            Ok(objects)
        })
        .await
    }

    async fn table_structure(&self, schema: &str, table: &str) -> Result<TableStructure, String> {
        check_schema(schema)?;
        let table = table.to_string();
        self.blocking(move |conn| structure(conn, &table)).await
    }

    async fn object_ddl(&self, schema: &str, name: &str, kind: &str, _oid: Option<u32>) -> Result<String, String> {
        check_schema(schema)?;
        let (name, kind) = (name.to_string(), kind.to_string());
        self.blocking(move |conn| {
            let found: Result<Option<String>, _> = conn.query_row(
                "SELECT sql FROM sqlite_master WHERE name = ?1 AND type = ?2",
                [name.as_str(), kind.as_str()],
                |r| r.get(0),
            );
            match found {
                Ok(Some(sql)) => Ok(format!("{sql};")),
                Ok(None) => Err("Este objeto no tiene definición propia (lo crea SQLite automáticamente).".to_string()),
                Err(rusqlite::Error::QueryReturnedNoRows) => Err("El objeto no existe.".to_string()),
                Err(e) => Err(err(e)),
            }
        })
        .await
    }

    async fn completion_fks(&self) -> Result<Vec<ForeignKey>, String> {
        self.blocking(|conn| all_foreign_keys(conn)).await
    }

    async fn er_graph(&self, _schema: &str, _table: Option<&str>, _depth: u8) -> Result<ErGraph, String> {
        Err(NOT_YET.to_string())
    }

    async fn design_review(&self, _schema: Option<&str>) -> Result<Vec<Finding>, String> {
        Err(NOT_YET.to_string())
    }

    async fn compare_schema(
        self: Arc<Self>,
        _schema: &str,
        _other: Arc<dyn RelationalEngine>,
        _other_schema: &str,
    ) -> Result<Comparison, String> {
        Err(NOT_YET.to_string())
    }

    async fn compare_tables(
        self: Arc<Self>,
        _table: TableRef<'_>,
        _other: Arc<dyn RelationalEngine>,
        _other_table: TableRef<'_>,
        _key_columns: &[String],
        _max_rows: usize,
    ) -> Result<TableDiff, String> {
        Err(NOT_YET.to_string())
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
        check_schema(schema)?;
        let sql = db::table_select_sql_for(&SQLITE, schema, table, filters, order, Some((limit, offset)))?;
        let started = Instant::now();
        let mut sets = self.run_user_sql(TABLE_TIMEOUT_MS, move |conn| run_statements(conn, &sql, limit as usize)).await?;
        let result = if sets.is_empty() { ResultSet::default() } else { sets.remove(0) };
        Ok(TablePage { result, estimated_rows: None, elapsed_ms: started.elapsed().as_millis() as u64 })
    }

    async fn count_rows(&self, schema: &str, table: &str, filters: &[ColumnFilter]) -> Result<i64, String> {
        check_schema(schema)?;
        let sql = format!(
            "SELECT count(*) FROM {}.{}{}",
            SQLITE.quote_ident(schema),
            SQLITE.quote_ident(table),
            db::build_where_for(&SQLITE, filters)?
        );
        self.run_user_sql(COUNT_TIMEOUT_MS, move |conn| conn.query_row(&sql, [], |r| r.get::<_, i64>(0))).await
    }

    async fn run_sql(&self, sql: &str, limit: usize, timeout_ms: u64) -> Result<QueryOutput, String> {
        check_sql(sql)?;
        db::refuse_destructive_in_production(self.production, sql)?;
        let sql = sql.to_string();
        let started = Instant::now();
        let results = self.run_user_sql(timeout_ms, move |conn| run_statements(conn, &sql, limit)).await?;
        Ok(QueryOutput { results, elapsed_ms: started.elapsed().as_millis() as u64 })
    }

    async fn run_sql_dry(&self, sql: &str, limit: usize, timeout_ms: u64) -> Result<QueryOutput, String> {
        if let Some(word) = crate::sqlscan::transaction_control(sql) {
            return Err(format!(
                "El ensayo con ROLLBACK no admite sentencias de control de transacción ({word}). Quítalas o ejecuta la consulta normalmente."
            ));
        }
        check_sql(sql)?;
        let sql = sql.to_string();
        let started = Instant::now();
        let results = self
            .run_user_sql(timeout_ms, move |conn| {
                conn.execute_batch("BEGIN")?;
                let outcome = run_statements(conn, &sql, limit);
                let rollback = conn.execute_batch("ROLLBACK").or_else(|_| conn.execute_batch("ROLLBACK"));
                let results = outcome?;
                rollback?;
                Ok(results)
            })
            .await?;
        Ok(QueryOutput { results, elapsed_ms: started.elapsed().as_millis() as u64 })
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
        check_schema(schema)?;
        let target = export::validate_path(path, format)?;
        let sql = db::table_select_sql_for(&SQLITE, schema, table, filters, order, None)?;
        let label = format!("{}.{}", SQLITE.quote_ident(schema), SQLITE.quote_ident(table));
        self.blocking(move |conn| write_query(conn, &sql, format, &target, &label)).await
    }

    async fn export_sql(&self, sql: &str, format: ExportFormat, path: &str) -> Result<u64, String> {
        check_sql(sql)?;
        let target = export::validate_path(path, format)?;
        let statement = sql.trim().trim_end_matches(';').trim().to_string();
        let label = SQLITE.quote_ident("resultado");
        let user_sql = self.user_sql.clone();
        self.blocking(move |conn| {
            user_sql.store(true, Ordering::SeqCst);
            let outcome = write_query(conn, &statement, format, &target, &label);
            user_sql.store(false, Ordering::SeqCst);
            outcome
        })
        .await
    }

    async fn preview_changes(&self, schema: &str, table: &str, changes: &ChangeSet) -> Result<Vec<String>, String> {
        check_schema(schema)?;
        let (table, changes) = (table.to_string(), changes.clone());
        self.blocking(move |conn| {
            let columns = editable_columns(conn, &table)?;
            Ok(edit::preview(&edit::plan_for(&SQLITE, MAIN, &table, &columns, &changes)?))
        })
        .await
    }

    async fn apply_changes(&self, schema: &str, table: &str, changes: &ChangeSet) -> Result<ApplyResult, String> {
        check_schema(schema)?;
        edit::refuse_deletes_in_production(self.production, changes)?;
        if self.is_read_only() {
            return Err(READ_ONLY_MESSAGE.to_string());
        }
        let (table, changes) = (table.to_string(), changes.clone());
        self.blocking(move |conn| {
            let columns = editable_columns(conn, &table)?;
            for update in &changes.updates {
                for name in update.set.keys() {
                    refuse_blob(&columns, name)?;
                }
            }
            for insert in &changes.inserts {
                for name in insert.values.keys() {
                    refuse_blob(&columns, name)?;
                }
            }
            let plans = edit::plan_for(&SQLITE, MAIN, &table, &columns, &changes)?;
            conn.execute_batch("BEGIN IMMEDIATE").map_err(err)?;
            let mut result = ApplyResult { updated: 0, deleted: 0, inserted: 0 };
            for (index, planned) in plans.iter().enumerate() {
                let outcome = conn.execute(&planned.sql, rusqlite::params_from_iter(planned.params.iter()));
                match outcome {
                    Ok(1) => match planned.kind {
                        ChangeKind::Update => result.updated += 1,
                        ChangeKind::Delete => result.deleted += 1,
                        ChangeKind::Insert => result.inserted += 1,
                    },
                    Ok(n) => {
                        let _ = conn.execute_batch("ROLLBACK");
                        return Err(format!(
                            "Cambio {} de {}: {} No se aplicó ningún cambio.",
                            index + 1,
                            plans.len(),
                            edit::describe_mismatch(planned.kind, n as u64)
                        ));
                    }
                    Err(e) => {
                        let _ = conn.execute_batch("ROLLBACK");
                        return Err(format!("Cambio {} de {}: {}\nNo se aplicó ningún cambio.", index + 1, plans.len(), err(e)));
                    }
                }
            }
            conn.execute_batch("COMMIT").map_err(|e| format!("No se pudo confirmar la transacción: {}", err(e)))?;
            Ok(result)
        })
        .await
    }

    async fn import_rows(
        &self,
        schema: &str,
        table: &str,
        columns: &[String],
        rows: &[Vec<Option<String>>],
        dry_run: bool,
    ) -> Result<ImportResult, String> {
        check_schema(schema)?;
        if self.is_read_only() {
            return Err("La sesión está en modo solo lectura. Habilita la escritura para importar.".to_string());
        }
        let (table, names, rows) = (table.to_string(), columns.to_vec(), rows.to_vec());
        self.blocking(move |conn| {
            let table_columns = editable_columns(conn, &table)?;
            let targets = import::resolve_columns(&names, &table_columns)?;
            import::check_rows(names.len(), &rows)?;
            for column in &targets {
                refuse_blob(&table_columns, &column.name)?;
            }
            let sql = format!(
                "INSERT INTO {}.{} ({}) VALUES ({})",
                SQLITE.quote_ident(MAIN),
                SQLITE.quote_ident(&table),
                targets.iter().map(|c| SQLITE.quote_ident(&c.name)).collect::<Vec<_>>().join(", "),
                (1..=targets.len()).map(|i| format!("?{i}")).collect::<Vec<_>>().join(", ")
            );
            conn.execute_batch("BEGIN IMMEDIATE").map_err(err)?;
            let mut inserted = 0u64;
            let outcome = (|| -> Result<(), String> {
                let mut stmt = conn.prepare(&sql).map_err(err)?;
                for (index, row) in rows.iter().enumerate() {
                    stmt.execute(rusqlite::params_from_iter(row.iter()))
                        .map_err(|e| format!("Fila {}: {}", index + 1, err(e)))?;
                    inserted += 1;
                }
                Ok(())
            })();
            match outcome {
                Ok(()) if !dry_run => {
                    conn.execute_batch("COMMIT").map_err(|e| format!("No se pudo confirmar la transacción: {}", err(e)))?;
                    Ok(ImportResult { inserted, rolled_back: false })
                }
                Ok(()) => {
                    conn.execute_batch("ROLLBACK").map_err(err)?;
                    Ok(ImportResult { inserted, rolled_back: true })
                }
                Err(e) => {
                    let _ = conn.execute_batch("ROLLBACK");
                    Err(format!("{e}\nNo se importó ninguna fila."))
                }
            }
        })
        .await
    }

    async fn drop_object(
        &self,
        schema: &str,
        name: &str,
        kind: &str,
        _cascade: bool,
        confirm: &str,
    ) -> Result<String, String> {
        crate::dropping::refuse_in_production(self.production)?;
        check_schema(schema)?;
        crate::dropping::check_confirm(name, confirm)?;
        if is_internal(name) {
            return Err("Los objetos del sistema no se pueden eliminar.".to_string());
        }
        let keyword = match kind {
            "table" => "TABLE",
            "view" => "VIEW",
            "index" => "INDEX",
            "trigger" => "TRIGGER",
            _ => return Err("Tipo de objeto no válido.".to_string()),
        };
        if self.is_read_only() {
            return Err("La sesión está en modo solo lectura. Habilita la escritura para eliminar.".to_string());
        }
        let sql = format!("DROP {keyword} {}.{}", SQLITE.quote_ident(MAIN), SQLITE.quote_ident(name));
        let statement = sql.clone();
        self.blocking(move |conn| conn.execute_batch(&statement).map_err(err)).await?;
        Ok(sql)
    }
}

/// Columnas de una tabla que se puede editar: no las del sistema ni las vistas (una vista no tiene clave propia).
fn editable_columns(conn: &Connection, table: &str) -> Result<Vec<ColumnInfo>, String> {
    if is_internal(table) {
        return Err("Las tablas del sistema no se pueden editar.".to_string());
    }
    match object_kind(conn, table)?.as_deref() {
        Some("table") => column_infos(conn, table),
        Some(_) => Err("Solo se pueden editar tablas, no vistas.".to_string()),
        None => Err("La tabla no existe.".to_string()),
    }
}

/// Un BLOB se muestra como su tamaño: escribir ese texto de vuelta destruiría el contenido.
fn refuse_blob(columns: &[ColumnInfo], name: &str) -> Result<(), String> {
    match columns.iter().find(|c| c.name == name) {
        Some(c) if c.data_type.to_uppercase().contains("BLOB") => {
            Err(format!("La columna \"{name}\" es BLOB: Hyrax no edita contenido binario."))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
#[path = "sqlite_tests.rs"]
mod tests;

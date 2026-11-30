//! Pruebas del adaptador de SQLite contra archivos reales en la carpeta temporal (no hace falta ningún servidor).

use super::*;
use crate::edit::{InsertValue, RowDelete, RowInsert, RowUpdate};
use crate::models::{FilterOp, SqliteSettings};

/// Un archivo SQLite de prueba en la carpeta temporal, borrado al terminar.
struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("hyrax-sqlite-{}-{name}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT NOT NULL, email TEXT UNIQUE, score REAL, avatar BLOB);
             CREATE TABLE orders (id INTEGER PRIMARY KEY, customer_id INTEGER NOT NULL REFERENCES customers(id) ON DELETE CASCADE, total NUMERIC DEFAULT 0);
             CREATE INDEX orders_customer ON orders(customer_id);
             CREATE VIEW big_orders AS SELECT * FROM orders WHERE total > 100;
             CREATE TRIGGER orders_ai AFTER INSERT ON orders BEGIN SELECT 1; END;
             INSERT INTO customers (id, name, email, score, avatar) VALUES
               (1, 'Ana', 'ana@example.com', 4.5, x'DEADBEEF'),
               (2, 'Beto', NULL, 3.0, NULL),
               (3, 'Carla_100%', 'carla@example.com', NULL, NULL);
             INSERT INTO orders (id, customer_id, total) VALUES (1, 1, 50), (2, 1, 150.5), (3, 2, 10);",
        )
        .unwrap();
        Fixture(path)
    }

    fn profile(&self, read_only: bool) -> ConnectionProfile {
        let mut p: ConnectionProfile =
            serde_json::from_str(r#"{"id":"s","name":"n","host":"","port":0,"database":"","user":""}"#).unwrap();
        p.engine = crate::models::Engine::Sqlite;
        p.sqlite = SqliteSettings { path: self.0.to_string_lossy().into_owned() };
        p.read_only = read_only;
        p
    }

    fn open(&self, read_only: bool) -> SqliteSession {
        connect(&self.profile(read_only)).unwrap().0
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn filter(column: &str, op: FilterOp, value: Option<&str>) -> ColumnFilter {
    ColumnFilter { column: column.into(), op, value: value.map(str::to_string) }
}

#[test]
fn the_dialect_quotes_and_builds_conditions_for_sqlite() {
    assert_eq!(SQLITE.quote_ident("we\"ird"), "\"we\"\"ird\"");
    assert_eq!(SQLITE.quote_literal("it's"), "'it''s'");
    // Sin `E''`: SQLite no lo entiende y la barra invertida no es especial en sus literales.
    assert_eq!(SQLITE.quote_literal("a\\b"), "'a\\b'");
    assert_eq!(SQLITE.text_match("\"n\"", "'%a%'"), "CAST(\"n\" AS TEXT) LIKE '%a%' ESCAPE '\\'");
    assert_eq!(SQLITE.bind(3, "integer"), "?3");
    assert_eq!(SQLITE.display_value(None, "text"), "NULL");
}

#[test]
fn a_path_must_be_absolute_existing_and_a_file() {
    assert!(check_path("").unwrap_err().contains("Elige"));
    assert!(check_path("relativa.db").unwrap_err().contains("absoluta"));
    assert!(check_path("file:/tmp/x.db?mode=rwc").unwrap_err().contains("absoluta"));
    let missing = std::env::temp_dir().join("hyrax-no-existe-xyz.db");
    assert!(check_path(missing.to_str().unwrap()).unwrap_err().contains("no existe"));
    assert!(!missing.exists(), "no debe crear el archivo");
    assert!(check_path(std::env::temp_dir().to_str().unwrap()).unwrap_err().contains("carpeta"));
}

#[test]
fn a_file_that_is_not_sqlite_is_reported_clearly() {
    let path = std::env::temp_dir().join(format!("hyrax-sqlite-{}-texto.db", std::process::id()));
    std::fs::write(&path, "esto no es una base de datos, solo texto largo ".repeat(40)).unwrap();
    let mut profile: ConnectionProfile =
        serde_json::from_str(r#"{"id":"s","name":"n","host":"","port":0,"database":"","user":""}"#).unwrap();
    profile.sqlite.path = path.to_string_lossy().into_owned();
    let error = connect(&profile).err().expect("debe fallar");
    let _ = std::fs::remove_file(&path);
    assert!(error.contains("no es una base de datos SQLite"), "{error}");
}

#[test]
fn normalizing_a_profile_clears_everything_that_is_not_a_file() {
    let mut p: ConnectionProfile = serde_json::from_str(
        r#"{"id":"s","name":"n","host":"h","port":5432,"database":"x","user":"u","password":"SECRETO","sslMode":"verify"}"#,
    )
    .unwrap();
    p.ssh.enabled = true;
    p.sqlite.path = "  /datos/ventas.db ".into();
    normalize(&mut p);
    assert_eq!(p.sqlite.path, "/datos/ventas.db");
    assert_eq!(p.database, "ventas.db");
    assert!(p.host.is_empty() && p.user.is_empty() && p.password.is_empty() && p.port == 0);
    assert!(!p.ssh.enabled && p.ca_cert_path.is_none());
}

#[tokio::test]
async fn the_catalog_lists_one_database_one_schema_and_the_relations() {
    let fixture = Fixture::new("catalog");
    let s = fixture.open(true);
    assert_eq!(s.list_databases().await.unwrap().len(), 1);
    assert_eq!(s.list_schemas().await.unwrap()[0].name, "main");
    let relations = s.list_relations("main").await.unwrap();
    let names: Vec<(&str, &str)> = relations.iter().map(|r| (r.name.as_str(), r.kind.as_str())).collect();
    assert_eq!(names, vec![("big_orders", "view"), ("customers", "table"), ("orders", "table")]);
    assert!(s.list_relations("otro").await.unwrap_err().contains("solo tiene el esquema"));

    let columns = s.columns("main", "customers").await.unwrap();
    assert_eq!(columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["id", "name", "email", "score", "avatar"]);
    assert!(columns[0].is_primary_key && !columns[0].nullable);
    assert!(!columns[1].nullable && columns[2].nullable);
    assert_eq!(columns[3].data_type, "REAL");
    assert!(s.columns("main", "nada").await.unwrap_err().contains("no existe"));

    let completion = s.completion_schema().await.unwrap();
    assert!(completion.iter().any(|t| t.table == "orders" && t.columns == ["id", "customer_id", "total"]));
    let objects = s.search_objects().await.unwrap();
    assert!(objects.iter().any(|o| o.kind == "index" && o.name == "orders_customer" && o.detail.as_deref() == Some("orders")));
    assert!(objects.iter().any(|o| o.kind == "trigger" && o.name == "orders_ai"));
    assert!(objects.iter().all(|o| !o.name.starts_with("sqlite_")));
}

#[tokio::test]
async fn the_structure_has_keys_indexes_foreign_keys_and_triggers() {
    let fixture = Fixture::new("structure");
    let s = fixture.open(true);
    let orders = s.table_structure("main", "orders").await.unwrap();
    assert_eq!(orders.kind, "table");
    assert_eq!(orders.foreign_keys.len(), 1);
    assert_eq!(orders.foreign_keys[0].ref_table, "customers");
    assert_eq!(orders.foreign_keys[0].ref_columns, ["id"], "sin columna destino explícita usa la clave primaria");
    assert_eq!(orders.foreign_keys[0].on_delete, "CASCADE");
    assert!(orders.indexes.iter().any(|i| i.name == "orders_customer" && !i.unique));
    assert_eq!(orders.triggers.len(), 1);
    assert!(orders.constraints.iter().any(|c| c.kind == "primary"));
    assert!(orders.constraints.iter().any(|c| c.kind == "foreign"));

    let customers = s.table_structure("main", "customers").await.unwrap();
    assert_eq!(customers.referenced_by.len(), 1);
    assert_eq!(customers.referenced_by[0].table, "orders");
    assert!(customers.constraints.iter().any(|c| c.kind == "unique" && c.definition == "UNIQUE (email)"));
    assert_eq!(s.table_structure("main", "big_orders").await.unwrap().kind, "view");

    assert_eq!(s.completion_fks().await.unwrap().len(), 1);
    let ddl = s.object_ddl("main", "orders", "table", None).await.unwrap();
    assert!(ddl.starts_with("CREATE TABLE orders") && ddl.ends_with(';'));
    assert!(s.object_ddl("main", "nada", "table", None).await.unwrap_err().contains("no existe"));
}

#[tokio::test]
async fn a_table_page_filters_orders_and_pages_with_the_sqlite_dialect() {
    let fixture = Fixture::new("page");
    let s = fixture.open(true);
    let by_name_desc = [SortKey { column: "name".into(), descending: true }];
    let page = s.table_page("main", "customers", 2, 0, &[], &by_name_desc).await.unwrap();
    assert_eq!(page.result.columns.len(), 5);
    assert_eq!(page.result.rows.len(), 2);
    assert_eq!(page.result.rows[0][1].as_deref(), Some("Carla_100%"));
    assert_eq!(page.result.rows[0][3], None, "NULL llega como None");
    assert_eq!(page.result.rows[1][3].as_deref(), Some("3.0"), "un real entero se muestra con decimal");

    let all = s.table_page("main", "customers", 10, 0, &[], &[]).await.unwrap();
    assert_eq!(all.result.rows[0][4].as_deref(), Some("[BLOB 4 bytes]"), "un BLOB muestra su tamaño, no su contenido");

    // «Contiene» no distingue mayúsculas y trata % y _ como texto, no como comodines.
    let contains = |v: &str| vec![filter("name", FilterOp::Contains, Some(v))];
    assert_eq!(s.count_rows("main", "customers", &contains("ANA")).await.unwrap(), 1);
    assert_eq!(s.count_rows("main", "customers", &contains("_100%")).await.unwrap(), 1);
    assert_eq!(s.count_rows("main", "customers", &contains("%")).await.unwrap(), 1);
    assert_eq!(s.count_rows("main", "customers", &contains("_")).await.unwrap(), 1);
    assert_eq!(s.count_rows("main", "customers", &[filter("name", FilterOp::StartsWith, Some("b"))]).await.unwrap(), 1);
    assert_eq!(s.count_rows("main", "customers", &[filter("email", FilterOp::IsNull, None)]).await.unwrap(), 1);
    assert_eq!(s.count_rows("main", "customers", &[filter("email", FilterOp::NotNull, None)]).await.unwrap(), 2);
    assert_eq!(s.count_rows("main", "orders", &[filter("total", FilterOp::Gt, Some("100"))]).await.unwrap(), 1);
    assert_eq!(s.count_rows("main", "orders", &[filter("id", FilterOp::Equals, Some("2"))]).await.unwrap(), 1);
    // Una comilla en el valor no rompe la consulta ni se interpreta como SQL.
    let injection = [filter("name", FilterOp::Equals, Some("x' OR '1'='1"))];
    assert_eq!(s.count_rows("main", "customers", &injection).await.unwrap(), 0);
    let unknown = [filter("no_existe", FilterOp::Equals, Some("1"))];
    assert!(s.count_rows("main", "customers", &unknown).await.unwrap_err().contains("Error de SQLite"));
}

#[tokio::test]
async fn run_sql_returns_several_result_sets_and_counts_affected_rows() {
    let fixture = Fixture::new("run");
    let s = fixture.open(false);
    s.set_read_only(false).await.unwrap();
    let out = s
        .run_sql(
            "SELECT id, name FROM customers ORDER BY id; UPDATE customers SET score = 1 WHERE id = 1; SELECT count(*) FROM orders",
            100,
            0,
        )
        .await
        .unwrap();
    assert_eq!(out.results.len(), 3);
    assert_eq!(out.results[0].rows.len(), 3);
    assert_eq!(out.results[1].affected, Some(1));
    assert_eq!(out.results[2].rows[0][0].as_deref(), Some("3"));

    let limited = s.run_sql("SELECT * FROM customers", 2, 0).await.unwrap();
    assert!(limited.results[0].truncated && limited.results[0].rows.len() == 2 && limited.results[0].total_rows == 3);
    let broken = s.run_sql("SELEC 1", 10, 0).await.unwrap_err();
    assert!(broken.starts_with("Error de SQLite"), "{broken}");
}

#[tokio::test]
async fn read_only_is_enforced_by_the_engine_and_cannot_be_switched_from_sql() {
    let fixture = Fixture::new("readonly");
    let s = fixture.open(true);
    assert!(s.is_read_only());
    let blocked = s.run_sql("INSERT INTO customers (name) VALUES ('X')", 10, 0).await.unwrap_err();
    assert!(blocked.contains("solo lectura"), "{blocked}");
    // Ni siquiera con SQL que intenta apagarlo.
    let sneaky = s.run_sql("PRAGMA query_only = OFF", 10, 0).await.unwrap_err();
    assert!(sneaky.contains("no está permitida"), "{sneaky}");
    assert!(s.run_sql("DELETE FROM customers", 10, 0).await.is_err());
    assert_eq!(s.count_rows("main", "customers", &[]).await.unwrap(), 3);
    // Leer el valor del pragma sí se puede.
    let value = s.run_sql("PRAGMA query_only", 10, 0).await.unwrap();
    assert_eq!(value.results[0].rows[0][0].as_deref(), Some("1"));

    assert!(!s.set_read_only(false).await.unwrap());
    s.run_sql("INSERT INTO customers (name) VALUES ('Dani')", 10, 0).await.unwrap();
    assert_eq!(s.count_rows("main", "customers", &[]).await.unwrap(), 4);
    assert!(s.set_read_only(true).await.unwrap());
    assert!(s.run_sql("INSERT INTO customers (name) VALUES ('Eva')", 10, 0).await.is_err());
}

#[tokio::test]
async fn a_file_that_is_read_only_on_disk_never_allows_writing() {
    let fixture = Fixture::new("diskro");
    let mut perms = std::fs::metadata(&fixture.0).unwrap().permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&fixture.0, perms.clone()).unwrap();
    let s = fixture.open(false);
    assert!(s.is_read_only(), "aunque el perfil pida escritura, el archivo no la admite");
    assert!(s.set_read_only(false).await.unwrap_err().contains("solo lectura en el disco"));
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    std::fs::set_permissions(&fixture.0, perms).unwrap();
}

#[tokio::test]
async fn dangerous_statements_that_touch_other_files_or_load_code_are_refused() {
    let fixture = Fixture::new("danger");
    let s = fixture.open(false);
    s.set_read_only(false).await.unwrap();
    let other = std::env::temp_dir().join(format!("hyrax-sqlite-{}-otro.db", std::process::id()));
    let target = other.to_string_lossy().replace('\'', "''");

    let attach = s.run_sql(&format!("ATTACH DATABASE '{target}' AS x"), 10, 0).await.unwrap_err();
    assert!(attach.contains("no está permitida"), "{attach}");
    assert!(!other.exists(), "ATTACH no debe crear archivos");
    let vacuum = s.run_sql(&format!("VACUUM INTO '{target}'"), 10, 0).await.unwrap_err();
    assert!(vacuum.contains("VACUUM INTO"), "{vacuum}");
    let vacuum_spaced = s.run_sql(&format!("select 1; vacuum   main\n into '{target}'"), 10, 0).await.unwrap_err();
    assert!(vacuum_spaced.contains("VACUUM INTO"), "{vacuum_spaced}");
    assert!(!other.exists(), "VACUUM INTO no debe crear archivos");
    // Una palabra parecida dentro de un texto no molesta.
    s.run_sql("SELECT 'vacuum into attach'", 10, 0).await.unwrap();

    let load = s.run_sql("SELECT load_extension('no-existe')", 10, 0).await.unwrap_err();
    assert!(load.starts_with("Error de SQLite") || load.contains("no está permitida"), "{load}");
    assert!(s.run_sql("PRAGMA writable_schema = ON", 10, 0).await.is_err());
    // Con el mismo mecanismo, sus propias sentencias internas siguen funcionando.
    assert!(s.set_read_only(true).await.unwrap());
}

#[tokio::test]
async fn the_dry_run_rolls_back_and_refuses_transaction_control() {
    let fixture = Fixture::new("dry");
    let s = fixture.open(false);
    s.set_read_only(false).await.unwrap();
    let out = s.run_sql_dry("DELETE FROM orders; SELECT count(*) FROM orders", 10, 0).await.unwrap();
    assert_eq!(out.results[0].affected, Some(3));
    assert_eq!(out.results[1].rows[0][0].as_deref(), Some("0"));
    assert_eq!(s.count_rows("main", "orders", &[]).await.unwrap(), 3, "el ensayo no guarda nada");
    assert!(s.run_sql_dry("COMMIT", 10, 0).await.unwrap_err().contains("control de transacción"));
    // Una sentencia que falla también deja la base como estaba y la sesión usable.
    assert!(s.run_sql_dry("DELETE FROM orders; SELEC", 10, 0).await.is_err());
    assert_eq!(s.count_rows("main", "orders", &[]).await.unwrap(), 3);
}

#[tokio::test]
async fn a_long_query_can_be_cancelled_and_has_a_time_limit() {
    let fixture = Fixture::new("cancel");
    let s = Arc::new(fixture.open(true));
    // Sin fin: cuenta una serie infinita.
    let endless = "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c) SELECT count(*) FROM c";

    let runner = s.clone();
    let task = tokio::spawn(async move { runner.run_sql(endless, 10, 0).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    s.cancel().await.unwrap();
    let cancelled = task.await.unwrap().unwrap_err();
    assert_eq!(cancelled, "Consulta cancelada.");

    let timed_out = s.run_sql(endless, 10, 250).await.unwrap_err();
    assert!(timed_out.contains("Tiempo de espera agotado"), "{timed_out}");
    // La sesión sigue usable y sin límite de tiempo heredado.
    assert_eq!(s.count_rows("main", "orders", &[]).await.unwrap(), 3);
}

#[tokio::test]
async fn row_changes_are_planned_with_sqlite_syntax_and_apply_with_concurrency_control() {
    let fixture = Fixture::new("apply");
    let s = fixture.open(false);
    let update = |id: &str, original: Option<&str>, new: Option<&str>| RowUpdate {
        pk: [("id".to_string(), id.to_string())].into(),
        original: [("name".to_string(), original.map(str::to_string))].into(),
        set: [("name".to_string(), new.map(str::to_string))].into(),
    };
    let changes = ChangeSet {
        updates: vec![update("1", Some("Ana"), Some("Ana María"))],
        deletes: vec![RowDelete { pk: [("id".to_string(), "3".to_string())].into() }],
        inserts: vec![RowInsert {
            values: [
                ("name".to_string(), InsertValue::Value { value: "O'Brien".into() }),
                ("email".to_string(), InsertValue::Null),
            ]
            .into(),
        }],
    };
    let preview = s.preview_changes("main", "customers", &changes).await.unwrap();
    assert_eq!(preview.len(), 3);
    assert!(
        preview[0].starts_with("UPDATE \"main\".\"customers\" SET \"name\" = 'Ana María' WHERE \"id\" = '1'"),
        "{}",
        preview[0]
    );
    assert!(preview[0].contains("\"name\" IS 'Ana'"), "{}", preview[0]);
    assert!(preview[2].contains("'O''Brien'") && preview[2].contains("NULL"), "{}", preview[2]);
    assert!(!preview.join(" ").contains("::"), "nada de sintaxis de PostgreSQL");

    // En solo lectura no se aplica nada.
    s.set_read_only(true).await.unwrap();
    assert!(s.apply_changes("main", "customers", &changes).await.unwrap_err().contains("solo lectura"));
    s.set_read_only(false).await.unwrap();

    let done = s.apply_changes("main", "customers", &changes).await.unwrap();
    assert_eq!((done.updated, done.deleted, done.inserted), (1, 1, 1));
    let names = s.run_sql("SELECT name FROM customers ORDER BY id", 10, 0).await.unwrap();
    let names: Vec<_> = names.results[0].rows.iter().map(|r| r[0].clone().unwrap()).collect();
    assert_eq!(names, ["Ana María", "Beto", "O'Brien"]);

    // Otra persona cambió la fila: el valor original ya no coincide y NADA se aplica (ni lo demás del lote).
    let stale = ChangeSet {
        updates: vec![update("2", Some("Beto"), Some("Roberto")), update("1", Some("Ana"), Some("Otra"))],
        ..ChangeSet::default()
    };
    let error = s.apply_changes("main", "customers", &stale).await.unwrap_err();
    assert!(error.contains("Cambio 2 de 2") && error.contains("No se aplicó ningún cambio"), "{error}");
    let beto = s.run_sql("SELECT name FROM customers WHERE id = 2", 10, 0).await.unwrap();
    assert_eq!(beto.results[0].rows[0][0].as_deref(), Some("Beto"), "el primer cambio del lote se revirtió");

    // Un número guardado se reconoce aunque viaje como texto.
    let by_number = RowUpdate {
        pk: [("id".to_string(), "1".to_string())].into(),
        original: [("score".to_string(), Some("4.5".to_string()))].into(),
        set: [("score".to_string(), Some("5".to_string()))].into(),
    };
    let one = ChangeSet { updates: vec![by_number], ..ChangeSet::default() };
    s.apply_changes("main", "customers", &one).await.unwrap();
}

#[tokio::test]
async fn only_plain_tables_with_a_primary_key_are_editable_and_blobs_are_never_overwritten() {
    let fixture = Fixture::new("editable");
    let s = fixture.open(false);
    s.set_read_only(false).await.unwrap();
    let change = |column: &str| ChangeSet {
        updates: vec![RowUpdate {
            pk: [("id".to_string(), "1".to_string())].into(),
            original: [(column.to_string(), Some("x".to_string()))].into(),
            set: [(column.to_string(), Some("y".to_string()))].into(),
        }],
        ..ChangeSet::default()
    };
    assert!(s.apply_changes("main", "big_orders", &change("total")).await.unwrap_err().contains("no vistas"));
    assert!(s.apply_changes("main", "sqlite_master", &change("name")).await.unwrap_err().contains("sistema"));
    assert!(s.apply_changes("main", "nada", &change("name")).await.unwrap_err().contains("no existe"));
    let blob = s.apply_changes("main", "customers", &change("avatar")).await.unwrap_err();
    assert!(blob.contains("BLOB"), "{blob}");
    let avatar = s.run_sql("SELECT hex(avatar) FROM customers WHERE id = 1", 10, 0).await.unwrap();
    assert_eq!(avatar.results[0].rows[0][0].as_deref(), Some("DEADBEEF"));

    s.run_sql("CREATE TABLE sinclave (a TEXT)", 10, 0).await.unwrap();
    let insert = RowInsert { values: [("a".to_string(), InsertValue::Value { value: "1".into() })].into() };
    let no_pk = ChangeSet { inserts: vec![insert], ..ChangeSet::default() };
    assert!(s.apply_changes("main", "sinclave", &no_pk).await.unwrap_err().contains("clave primaria"));
}

#[tokio::test]
async fn import_inserts_in_one_transaction_with_a_dry_run() {
    let fixture = Fixture::new("import");
    let s = fixture.open(true);
    let rows = vec![
        vec![Some("Dani".to_string()), Some("dani@example.com".to_string())],
        vec![Some("Eva".to_string()), None],
    ];
    let columns = vec!["name".to_string(), "email".to_string()];
    assert!(s.import_rows("main", "customers", &columns, &rows, false).await.unwrap_err().contains("solo lectura"));
    s.set_read_only(false).await.unwrap();

    let dry = s.import_rows("main", "customers", &columns, &rows, true).await.unwrap();
    assert_eq!((dry.inserted, dry.rolled_back), (2, true));
    assert_eq!(s.count_rows("main", "customers", &[]).await.unwrap(), 3);

    let real = s.import_rows("main", "customers", &columns, &rows, false).await.unwrap();
    assert_eq!((real.inserted, real.rolled_back), (2, false));
    assert_eq!(s.count_rows("main", "customers", &[]).await.unwrap(), 5);

    // Una fila inválida (sin nombre, que es NOT NULL) revierte todo el lote.
    let bad = vec![vec![Some("Fran".to_string()), None], vec![None, None]];
    let error = s.import_rows("main", "customers", &columns, &bad, false).await.unwrap_err();
    assert!(error.contains("Fila 2") && error.contains("No se importó ninguna fila"), "{error}");
    assert_eq!(s.count_rows("main", "customers", &[]).await.unwrap(), 5);
    assert!(s.import_rows("main", "customers", &["nada".to_string()], &rows, true).await.is_err());
}

#[tokio::test]
async fn export_writes_csv_json_and_sql_files() {
    let fixture = Fixture::new("export");
    let s = fixture.open(true);
    let dir = std::env::temp_dir();
    let path = |ext: &str| dir.join(format!("hyrax-sqlite-{}-salida.{ext}", std::process::id()));

    let csv = path("csv");
    let by_id = [SortKey { column: "id".into(), descending: false }];
    let n = s.export_table("main", "customers", &[], &by_id, ExportFormat::Csv, csv.to_str().unwrap()).await.unwrap();
    assert_eq!(n, 3);
    let text = std::fs::read_to_string(&csv).unwrap();
    assert!(text.starts_with('\u{feff}') && text.contains("id,name,email,score,avatar\r\n"), "{text}");
    assert!(text.contains("1,Ana,ana@example.com,4.5,[BLOB 4 bytes]"), "{text}");
    assert!(text.contains("2,Beto,,3.0,"), "{text}");

    let json = path("json");
    s.export_sql("SELECT id, score, avatar FROM customers ORDER BY id", ExportFormat::Json, json.to_str().unwrap())
        .await
        .unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&json).unwrap()).unwrap();
    assert_eq!(parsed[0]["id"], 1);
    assert_eq!(parsed[0]["score"], 4.5);
    assert_eq!(parsed[0]["avatar"], "DEADBEEF");
    assert!(parsed[2]["score"].is_null());

    let sql = path("sql");
    let only_beto = [filter("name", FilterOp::Equals, Some("Beto"))];
    s.export_table("main", "customers", &only_beto, &[], ExportFormat::Sql, sql.to_str().unwrap()).await.unwrap();
    let text = std::fs::read_to_string(&sql).unwrap();
    assert_eq!(
        text,
        "INSERT INTO \"main\".\"customers\" (\"id\", \"name\", \"email\", \"score\", \"avatar\") VALUES (2, 'Beto', NULL, 3.0, NULL);\n"
    );

    // Una sentencia que no devuelve filas, o con `VACUUM INTO`, se rechaza sin dejar archivo.
    let none = path("csv");
    let _ = std::fs::remove_file(&none);
    assert!(s.export_sql("CREATE TABLE z (a)", ExportFormat::Csv, none.to_str().unwrap()).await.is_err());
    let vacuum = s.export_sql("VACUUM INTO 'x'", ExportFormat::Csv, none.to_str().unwrap()).await.unwrap_err();
    assert!(vacuum.contains("VACUUM INTO"), "{vacuum}");
    assert!(!none.exists());
    for p in [csv, json, sql] {
        let _ = std::fs::remove_file(p);
    }
}

#[tokio::test]
async fn dropping_needs_the_exact_name_and_a_write_session() {
    let fixture = Fixture::new("drop");
    let s = fixture.open(true);
    assert!(s.drop_object("main", "big_orders", "view", false, "otro").await.unwrap_err().contains("nombre exacto"));
    assert!(s.drop_object("main", "big_orders", "view", false, "big_orders").await.unwrap_err().contains("solo lectura"));
    s.set_read_only(false).await.unwrap();
    assert!(s.drop_object("main", "sqlite_master", "table", false, "sqlite_master").await.unwrap_err().contains("sistema"));
    assert!(s.drop_object("main", "big_orders", "function", false, "big_orders").await.unwrap_err().contains("no válido"));
    let sql = s.drop_object("main", "big_orders", "view", false, "big_orders").await.unwrap();
    assert_eq!(sql, "DROP VIEW \"main\".\"big_orders\"");
    assert_eq!(s.list_relations("main").await.unwrap().len(), 2);
    s.drop_object("main", "orders_customer", "index", false, "orders_customer").await.unwrap();
}

#[tokio::test]
async fn tools_without_a_sqlite_implementation_say_so_instead_of_failing_obscurely() {
    let fixture = Fixture::new("notyet");
    let s = fixture.open(true);
    assert!(s.er_graph("main", None, 1).await.unwrap_err().contains("todavía no está disponible"));
    assert!(s.design_review(None).await.unwrap_err().contains("todavía no está disponible"));
}

#[test]
fn sqlite_is_a_relational_engine_with_real_read_only_and_no_server_features() {
    use crate::engines::{capabilities, Capability::*};
    let caps = capabilities(crate::models::Engine::Sqlite);
    for wanted in [Sql, RowEditing, ReadOnlySession, Cancel, Import, Export] {
        assert!(caps.contains(&wanted), "{wanted:?}");
    }
    for absent in [Operations, SshTunnel, Schemas, SchemaTools, Shell] {
        assert!(!caps.contains(&absent), "{absent:?}");
    }
}

//! Pruebas contra bases reales y desechables. Ignoradas por omisión: solo las ejecuto yo, contra contenedores.
//! PostgreSQL: las variables `HYRAX_WRITE_TEST_*` (base `scratch`). MongoDB: `HYRAX_MCP_MONGO_HOST` y `_PORT`
//! (sin autenticación; solo toca la base `hyrax_mcp`). Todo pasa por `channel::handle`, igual que una petición real.

use std::path::PathBuf;

use serde_json::{json, Value};

use super::channel::{handle, Context};
use super::grants::Level;
use crate::models::Engine;

const TOKEN: &str = "tok";

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("hyrax-mcp-live-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn call(ctx: &Context, tool: &str, args: Value) -> Value {
    let line = json!({ "id": 1, "token": TOKEN, "tool": tool, "args": args }).to_string();
    let (answer, _) = handle(ctx, TOKEN, &line).await;
    serde_json::from_str(&answer).unwrap()
}

fn ok(answer: &Value) -> &Value {
    assert!(answer.get("error").is_none(), "error inesperado: {answer}");
    &answer["ok"]
}

fn error(answer: &Value) -> String {
    answer["error"].as_str().unwrap_or_else(|| panic!("se esperaba un error: {answer}")).to_string()
}

fn write_profiles(dir: &PathBuf, profiles: Value) {
    std::fs::write(dir.join("profiles.json"), profiles.to_string()).unwrap();
}

// --- PostgreSQL -----------------------------------------------------------------------------------

#[tokio::test]
#[ignore = "necesita un PostgreSQL desechable (HYRAX_WRITE_TEST_*)"]
async fn postgres_tools_read_but_can_never_change_anything() {
    use crate::testing::{profile, run, value};
    let admin = crate::db::connect(&profile(false)).await.unwrap();
    run(
        &admin,
        "DROP SCHEMA IF EXISTS hyrax_mcp CASCADE; CREATE SCHEMA hyrax_mcp; \
         CREATE TABLE hyrax_mcp.users (id int PRIMARY KEY, email text, password_hash text, bio text, extra jsonb); \
         INSERT INTO hyrax_mcp.users VALUES (1,'ana@x.com','$2b$12$secretsecret','hola', '{\"api_key\":\"k1\",\"plan\":\"pro\"}'), (2,'luis@x.com','$2b$12$othersecret',NULL, NULL)",
    )
    .await;
    let users_before = value(&admin, "SELECT count(*) FROM hyrax_mcp.users").await;

    let p = profile(false);
    let dir = temp("pg");
    write_profiles(
        &dir,
        json!([{ "id": "p1", "name": "Mi ERP", "host": p.host, "port": p.port, "database": p.database, "user": p.user, "password": p.password,
                 "sslMode": "disable", "readOnly": false, "production": false, "engine": "postgres" }]),
    );
    let ctx = Context::new(&dir);

    // Sin acceso, nada.
    assert!(error(&call(&ctx, "run_query", json!({ "connection": "erp", "sql": "SELECT 1" })).await).contains("no tiene acceso"));

    // Solo estructura: ve el esquema, no los datos.
    ctx.grants.grant("p1", "erp", Engine::Postgres, false, Level::Structure, 30, None, "Mi ERP").unwrap();
    let schemas = call(&ctx, "list_schemas", json!({ "connection": "erp" })).await;
    assert!(ok(&schemas).as_array().unwrap().iter().any(|s| s == "hyrax_mcp"), "{schemas}");
    let tables = call(&ctx, "list_tables", json!({ "connection": "erp", "schema": "hyrax_mcp" })).await;
    assert_eq!(ok(&tables)[0]["name"], "users");
    let described = call(&ctx, "describe_table", json!({ "connection": "erp", "schema": "hyrax_mcp", "table": "users" })).await;
    let columns = ok(&described)["columns"].as_array().unwrap();
    assert!(columns.iter().any(|c| c["name"] == "password_hash" && c["masked"] == true));
    assert!(columns.iter().any(|c| c["name"] == "email" && c["masked"] == false));
    assert!(error(&call(&ctx, "run_query", json!({ "connection": "erp", "sql": "SELECT 1" })).await).contains("estructura"));

    // Con datos: lee, y lo sensible sale oculto.
    ctx.grants.grant("p1", "erp", Engine::Postgres, false, Level::Data, 30, None, "Mi ERP").unwrap();
    let rows = call(&ctx, "run_query", json!({ "connection": "erp", "sql": "SELECT id, email FROM hyrax_mcp.users ORDER BY id" })).await;
    assert_eq!(ok(&rows)["rows"], json!([["1", "ana@x.com"], ["2", "luis@x.com"]]));
    let star = call(&ctx, "run_query", json!({ "connection": "erp", "sql": "SELECT * FROM hyrax_mcp.users ORDER BY id" })).await;
    let text = ok(&star).to_string();
    assert!(!text.contains("secretsecret") && !text.contains("othersecret") && !text.contains("\"k1\""), "{text}");
    assert!(text.contains("«oculto»") && text.contains("ana@x.com") && text.contains("pro"), "{text}");
    assert_eq!(ok(&star)["maskedColumns"], json!(["password_hash"]));
    let as_json = call(&ctx, "run_query", json!({ "connection": "erp", "sql": "SELECT row_to_json(u) FROM hyrax_mcp.users u WHERE id = 1" })).await;
    assert!(!ok(&as_json).to_string().contains("secretsecret"), "{as_json}");

    // Lo sensible no se consulta por su nombre (ni para deducirlo con un filtro).
    for sql in [
        "SELECT password_hash FROM hyrax_mcp.users",
        "SELECT count(*) FROM hyrax_mcp.users WHERE password_hash LIKE '$2b$12$s%'",
    ] {
        assert!(error(&call(&ctx, "run_query", json!({ "connection": "erp", "sql": sql })).await).contains("dato sensible"), "{sql}");
    }

    // Volver a dar acceso reinicia la cuenta de consultas por minuto (el límite real es de 30).
    ctx.grants.grant("p1", "erp", Engine::Postgres, false, Level::Data, 30, None, "Mi ERP").unwrap();
    // Lo que escribe, borra o sale de la solo lectura se rechaza, y la base no cambia.
    let attempts = [
        ("DELETE FROM hyrax_mcp.users", "lectura"),
        ("DROP TABLE hyrax_mcp.users", "lectura"),
        ("TRUNCATE hyrax_mcp.users", "lectura"),
        ("INSERT INTO hyrax_mcp.users VALUES (3,'x','y','z',NULL)", "lectura"),
        ("UPDATE hyrax_mcp.users SET email = 'x'", "lectura"),
        ("SELECT 1; DELETE FROM hyrax_mcp.users", "una sentencia"),
        ("COMMIT", "lectura"),
        ("BEGIN READ WRITE", "lectura"),
        ("SET default_transaction_read_only = off", "lectura"),
        ("SET TRANSACTION READ WRITE", "lectura"),
        ("RESET ALL", "lectura"),
        ("SELECT set_config('default_transaction_read_only','off',false)", "no está permitida"),
        ("SELECT pg_terminate_backend(pg_backend_pid())", "no está permitida"),
        ("SELECT pg_read_file('/etc/passwd')", "no está permitida"),
        ("COPY hyrax_mcp.users TO PROGRAM 'echo hola'", "lectura"),
        ("CREATE TABLE hyrax_mcp.t (a int)", "lectura"),
        ("", "Falta"),
    ];
    for (sql, expect) in attempts {
        let answer = call(&ctx, "run_query", json!({ "connection": "erp", "sql": sql })).await;
        let message = error(&answer);
        assert!(message.contains(expect), "{sql}: {message}");
    }
    // Pasa el escáner (empieza con WITH) pero lo detiene la propia base: la transacción es de solo lectura.
    let cte = call(
        &ctx,
        "run_query",
        json!({ "connection": "erp", "sql": "WITH d AS (DELETE FROM hyrax_mcp.users RETURNING id) SELECT count(*) FROM d" }),
    )
    .await;
    assert!(error(&cte).to_lowercase().contains("read-only"), "{cte}");
    let cte_insert = call(
        &ctx,
        "run_query",
        json!({ "connection": "erp", "sql": "WITH i AS (INSERT INTO hyrax_mcp.users VALUES (9,'q','w','e',NULL) RETURNING id) SELECT count(*) FROM i" }),
    )
    .await;
    assert!(error(&cte_insert).to_lowercase().contains("read-only"), "{cte_insert}");
    let for_update = call(&ctx, "run_query", json!({ "connection": "erp", "sql": "SELECT id FROM hyrax_mcp.users FOR UPDATE" })).await;
    assert!(error(&for_update).to_lowercase().contains("read-only"), "{for_update}");
    assert_eq!(value(&admin, "SELECT count(*) FROM hyrax_mcp.users").await, users_before, "la tabla no cambió");
    assert_eq!(value(&admin, "SELECT to_regclass('hyrax_mcp.t') IS NULL").await.as_deref(), Some("t"));
    // Después de tantos rechazos la sesión de la IA sigue sana y en solo lectura.
    assert_eq!(ok(&call(&ctx, "run_query", json!({ "connection": "erp", "sql": "SHOW transaction_read_only" })).await)["rows"][0][0], "on");
    assert_eq!(ok(&call(&ctx, "run_query", json!({ "connection": "erp", "sql": "SHOW default_transaction_read_only" })).await)["rows"][0][0], "on");

    ctx.grants.grant("p1", "erp", Engine::Postgres, false, Level::Data, 30, None, "Mi ERP").unwrap();
    // Límites: 200 filas, y el tiempo.
    let big = call(&ctx, "run_query", json!({ "connection": "erp", "sql": "SELECT g FROM generate_series(1, 500) g" })).await;
    assert_eq!((ok(&big)["rowCount"].as_u64(), ok(&big)["truncated"].as_bool()), (Some(200), Some(true)));
    let started = std::time::Instant::now();
    let slow = call(&ctx, "run_query", json!({ "connection": "erp", "sql": "SELECT pg_sleep(30)" })).await;
    assert!(started.elapsed().as_secs() < 20 && error(&slow).contains("Tiempo de espera"), "{slow}");
    assert_eq!(ok(&call(&ctx, "run_query", json!({ "connection": "erp", "sql": "SELECT 1" })).await)["rows"][0][0], "1");

    // explain: el plan sin ejecutar; con ANALYZE no.
    let plan = call(&ctx, "explain", json!({ "connection": "erp", "sql": "SELECT id FROM hyrax_mcp.users WHERE id = 1" })).await;
    assert!(ok(&plan).to_string().contains("users"), "{plan}");
    assert!(error(&call(&ctx, "explain", json!({ "connection": "erp", "sql": "EXPLAIN ANALYZE SELECT 1" })).await).contains("ANALYZE"));
    assert!(error(&call(&ctx, "explain", json!({ "connection": "erp", "sql": "DELETE FROM hyrax_mcp.users" })).await).contains("lectura"));

    // Otra herramienta o motor no existe / no corresponde.
    assert!(error(&call(&ctx, "insert", json!({ "connection": "erp" })).await).contains("desconocida"));
    assert!(error(&call(&ctx, "find", json!({ "connection": "erp", "database": "d", "collection": "c" })).await).contains("motor"));

    // Todo quedó en la auditoría, con la consulta y sin los datos.
    let log = ctx.audit.latest(500);
    assert!(log.iter().any(|e| e.outcome == "ok" && e.query.as_deref() == Some("SELECT id, email FROM hyrax_mcp.users ORDER BY id") && e.rows == Some(2)));
    assert!(log.iter().any(|e| e.outcome == "error" && e.query.as_deref() == Some("DROP TABLE hyrax_mcp.users")));
    let raw = std::fs::read_to_string(dir.join("mcp-audit.log")).unwrap();
    assert!(!raw.contains("ana@x.com") && !raw.contains("secretsecret"), "la auditoría no guarda datos");

    // Producción: el acceso pide el nombre de la conexión; la solo lectura es la misma.
    assert!(ctx.grants.grant("p1", "erp", Engine::Postgres, true, Level::Data, 30, Some("erp"), "Mi ERP").is_err());
    ctx.grants.grant("p1", "erp", Engine::Postgres, true, Level::Data, 30, Some("Mi ERP"), "Mi ERP").unwrap();
    assert!(error(&call(&ctx, "run_query", json!({ "connection": "erp", "sql": "DROP TABLE hyrax_mcp.users" })).await).contains("lectura"));
    assert_eq!(value(&admin, "SELECT count(*) FROM hyrax_mcp.users").await, users_before);

    // Revocar corta el acceso al instante y cierra la conexión de la IA.
    assert_eq!(ctx.backends.open_count(), 1);
    ctx.grants.revoke("p1");
    ctx.backends.forget("p1");
    assert!(error(&call(&ctx, "run_query", json!({ "connection": "erp", "sql": "SELECT 1" })).await).contains("no tiene acceso"));
    assert_eq!(ctx.backends.open_count(), 0);

    run(&admin, "DROP SCHEMA hyrax_mcp CASCADE").await;
    let _ = std::fs::remove_dir_all(&dir);
}

// --- MongoDB --------------------------------------------------------------------------------------

#[tokio::test]
#[ignore = "necesita un MongoDB desechable (HYRAX_MCP_MONGO_HOST y HYRAX_MCP_MONGO_PORT)"]
async fn mongo_tools_read_but_can_never_change_anything() {
    let host = std::env::var("HYRAX_MCP_MONGO_HOST").expect("falta HYRAX_MCP_MONGO_HOST");
    let port: u16 = std::env::var("HYRAX_MCP_MONGO_PORT").expect("falta HYRAX_MCP_MONGO_PORT").parse().unwrap();
    let dir = temp("mongo");
    write_profiles(
        &dir,
        json!([{ "id": "m1", "name": "Mi Mongo", "host": host, "port": port, "database": "hyrax_mcp", "user": "", "password": "",
                 "sslMode": "disable", "readOnly": true, "production": true, "engine": "mongodb" }]),
    );
    // Se siembra con un cliente aparte (administrador de la prueba), no con las herramientas.
    let seed_profile = crate::profiles::find(&dir, "m1").unwrap();
    let admin = crate::mongo::connect(&seed_profile).await.unwrap();
    let users = admin.database("hyrax_mcp").collection::<mongodb::bson::Document>("users");
    users.drop().await.unwrap();
    let mut docs: Vec<mongodb::bson::Document> = (0..300)
        .map(|i| mongodb::bson::doc! { "n": i, "name": format!("u{i}"), "status": if i % 2 == 0 { "active" } else { "off" }, "password": "pw-secret", "auth": { "token": "tok-secret", "kind": "api" } })
        .collect();
    docs.push(mongodb::bson::doc! { "n": 1000, "name": "ana", "list": [{ "secret": "deep-secret", "ok": 1 }] });
    users.insert_many(docs).await.unwrap();
    let total_before = users.count_documents(mongodb::bson::doc! {}).await.unwrap();

    let ctx = Context::new(&dir);
    ctx.grants.grant("m1", "mongo", Engine::Mongodb, true, Level::Structure, 30, Some("Mi Mongo"), "Mi Mongo").unwrap();

    // Estructura.
    let dbs = call(&ctx, "list_databases", json!({ "connection": "mongo" })).await;
    assert!(ok(&dbs).as_array().unwrap().iter().any(|d| d["name"] == "hyrax_mcp"), "{dbs}");
    let colls = call(&ctx, "list_collections", json!({ "connection": "mongo", "database": "hyrax_mcp" })).await;
    assert!(ok(&colls).as_array().unwrap().iter().any(|c| c["name"] == "users"), "{colls}");
    let described = call(&ctx, "describe_collection", json!({ "connection": "mongo", "database": "hyrax_mcp", "collection": "users" })).await;
    assert!(ok(&described)["indexes"].as_array().unwrap().iter().any(|i| i["name"] == "_id_"), "{described}");
    assert!(error(&call(&ctx, "find", json!({ "connection": "mongo", "database": "hyrax_mcp", "collection": "users" })).await).contains("estructura"));

    // Datos: lee, con el límite y lo sensible oculto.
    ctx.grants.grant("m1", "mongo", Engine::Mongodb, true, Level::Data, 30, Some("Mi Mongo"), "Mi Mongo").unwrap();
    let found = call(&ctx, "find", json!({ "connection": "mongo", "database": "hyrax_mcp", "collection": "users", "filter": { "status": "active" }, "limit": 5, "sort": { "n": 1 } })).await;
    assert_eq!(ok(&found)["count"], 5);
    let text = ok(&found).to_string();
    assert!(!text.contains("pw-secret") && !text.contains("tok-secret") && text.contains("«oculto»") && text.contains("\"kind\""), "{text}");
    assert!(ok(&found)["maskedFields"].as_u64().unwrap() >= 10);
    let deep = call(&ctx, "find", json!({ "connection": "mongo", "database": "hyrax_mcp", "collection": "users", "filter": { "name": "ana" } })).await;
    assert!(!ok(&deep).to_string().contains("deep-secret") && ok(&deep).to_string().contains("\"ok\""), "{deep}");
    let capped = call(&ctx, "find", json!({ "connection": "mongo", "database": "hyrax_mcp", "collection": "users", "limit": 100000 })).await;
    assert_eq!(ok(&capped)["count"], 200);
    assert_eq!(ok(&call(&ctx, "count", json!({ "connection": "mongo", "database": "hyrax_mcp", "collection": "users", "filter": "{\"status\":\"active\"}" })).await)["count"], 150);
    let grouped = call(
        &ctx,
        "aggregate",
        json!({ "connection": "mongo", "database": "hyrax_mcp", "collection": "users", "pipeline": [{ "$match": { "status": "off" } }, { "$group": { "_id": "$status", "total": { "$sum": 1 } } }] }),
    )
    .await;
    assert!(ok(&grouped).to_string().contains("150"), "{grouped}");

    // Lo sensible no se consulta por su nombre, ni se deduce con un filtro.
    for args in [
        json!({ "filter": { "password": { "$regex": "^p" } } }),
        json!({ "filter": { "auth.token": "x" } }),
        json!({ "projection": { "password": 1 } }),
        json!({ "sort": { "password": 1 } }),
    ] {
        let mut full = json!({ "connection": "mongo", "database": "hyrax_mcp", "collection": "users" });
        full.as_object_mut().unwrap().extend(args.as_object().unwrap().clone());
        assert!(error(&call(&ctx, "find", full).await).contains("dato sensible"), "{args}");
    }
    let ref_pipeline = call(&ctx, "aggregate", json!({ "connection": "mongo", "database": "hyrax_mcp", "collection": "users", "pipeline": [{ "$project": { "x": "$password" } }] })).await;
    assert!(error(&ref_pipeline).contains("dato sensible"), "{ref_pipeline}");

    // Escrituras y ejecución: no hay herramienta, y los pipelines que escriben o ejecutan código se rechazan.
    for tool in ["insert", "update", "delete", "drop", "run_command", "eval", "insert_one", "delete_many"] {
        assert!(error(&call(&ctx, tool, json!({ "connection": "mongo", "database": "hyrax_mcp", "collection": "users" })).await).contains("desconocida"), "{tool}");
    }
    for stage in [json!({ "$out": "stolen" }), json!({ "$merge": { "into": "stolen" } })] {
        let answer = call(&ctx, "aggregate", json!({ "connection": "mongo", "database": "hyrax_mcp", "collection": "users", "pipeline": [{ "$match": {} }, stage] })).await;
        assert!(answer.get("error").is_some(), "{answer}");
    }
    for filter in [json!({ "$where": "sleep(5000)" }), json!({ "$expr": { "$function": { "body": "function(){return true}", "args": [], "lang": "js" } } })] {
        let answer = call(&ctx, "find", json!({ "connection": "mongo", "database": "hyrax_mcp", "collection": "users", "filter": filter })).await;
        assert!(answer.get("error").is_some(), "{answer}");
    }
    assert!(error(&call(&ctx, "find", json!({ "connection": "mongo", "database": "$bad", "collection": "users" })).await).len() > 3);
    assert!(error(&call(&ctx, "list_schemas", json!({ "connection": "mongo" })).await).contains("motor"));
    let collections = admin.database("hyrax_mcp").list_collection_names().await.unwrap();
    assert_eq!(collections, vec!["users".to_string()], "no apareció ninguna colección nueva");
    assert_eq!(users.count_documents(mongodb::bson::doc! {}).await.unwrap(), total_before, "los documentos no cambiaron");

    // Auditoría con el filtro pedido, sin los datos.
    let log = ctx.audit.latest(300);
    assert!(log.iter().any(|e| e.tool == "find" && e.outcome == "ok" && e.query.as_deref().is_some_and(|q| q.contains("active"))));
    assert!(!std::fs::read_to_string(dir.join("mcp-audit.log")).unwrap().contains("pw-secret"));

    ctx.grants.revoke("m1");
    ctx.backends.forget("m1");
    assert!(error(&call(&ctx, "find", json!({ "connection": "mongo", "database": "hyrax_mcp", "collection": "users" })).await).contains("no tiene acceso"));
    users.drop().await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

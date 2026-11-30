//! Importar conexiones desde DBeaver (`data-sources.json`) y pgAdmin (`servers.json`).
//!
//! Regla de seguridad: **nunca se leen contraseñas ni secretos**. Se toman solo los campos que se nombran
//! aquí (host, puerto, base, usuario, modo TLS, túnel SSH sin su contraseña); el resto del JSON se ignora.
//! DBeaver guarda las credenciales cifradas en otro archivo (`credentials-config.json`) que no se toca.
//! El contenido del archivo tampoco viaja a la interfaz: solo el resultado ya filtrado.

use serde::Serialize;
use serde_json::Value;

use crate::models::{ConnectionProfile, Engine, SshSettings, SslMode};

pub const MAX_IMPORT_BYTES: u64 = 2 * 1024 * 1024;
const MAX_CONNECTIONS: usize = 500;

/// Avisos que la interfaz traduce (códigos, no texto).
pub const NOTE_NO_USER: &str = "no_user";
pub const NOTE_SSL_PREFER: &str = "ssl_prefer";
pub const NOTE_SSH_NO_USER: &str = "ssh_no_user";

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    /// Perfil listo para guardar salvo el `id`, que pone quien lo guarda. Sin contraseñas.
    pub profile: ConnectionProfile,
    /// Carpeta o grupo de origen, si lo había.
    pub group: Option<String>,
    pub notes: Vec<String>,
    /// Ya hay una conexión guardada con el mismo motor, host, puerto, base y usuario.
    pub duplicate: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    /// `dbeaver` o `pgadmin`.
    pub source: String,
    pub candidates: Vec<Candidate>,
    /// Conexiones de otros motores (MySQL, Oracle…) que no se importan.
    pub skipped: usize,
}

pub fn parse(text: &str, existing: &[ConnectionProfile]) -> Result<Preview, String> {
    let root: Value = serde_json::from_str(text).map_err(|_| "El archivo no es un JSON válido.".to_string())?;
    let mut preview = if root.get("Servers").is_some_and(Value::is_object) {
        parse_pgadmin(&root)
    } else if root.get("connections").is_some_and(Value::is_object) {
        parse_dbeaver(&root)
    } else {
        return Err(
            "El archivo no es una exportación de DBeaver (data-sources.json) ni de pgAdmin (servers.json)."
                .to_string(),
        );
    };
    for c in preview.candidates.iter_mut() {
        c.duplicate = existing.iter().any(|p| same_target(p, &c.profile));
    }
    Ok(preview)
}

fn same_target(a: &ConnectionProfile, b: &ConnectionProfile) -> bool {
    a.engine == b.engine
        && a.host.eq_ignore_ascii_case(&b.host)
        && a.port == b.port
        && a.database == b.database
        && a.user == b.user
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).map(str::trim).unwrap_or("")
}

/// Los puertos llegan como número o como texto según la versión de la herramienta.
fn port_of(value: &Value, key: &str) -> Option<u16> {
    match value.get(key)? {
        Value::Number(n) => n.as_u64().and_then(|n| u16::try_from(n).ok()),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
    .filter(|p| *p > 0)
}

fn flag(value: &Value, key: &str) -> bool {
    match value.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        Some(Value::String(s)) => matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1"),
        _ => false,
    }
}

fn blank_profile(name: &str, engine: Engine) -> ConnectionProfile {
    ConnectionProfile {
        id: String::new(),
        name: name.to_string(),
        host: String::new(),
        port: if engine == Engine::Mongodb { 27017 } else { 5432 },
        database: String::new(),
        user: String::new(),
        password: String::new(),
        ssl_mode: SslMode::Disable,
        read_only: true,
        production: false,
        ca_cert_path: None,
        has_password: false,
        ssh: SshSettings::default(),
        engine,
        mongo: Default::default(),
        sqlite: Default::default(),
        redis: Default::default(),
    }
}

fn finish(mut profile: ConnectionProfile, group: Option<String>, mut notes: Vec<String>) -> Option<Candidate> {
    if profile.host.is_empty() {
        return None;
    }
    if profile.engine == Engine::Postgres && profile.database.is_empty() {
        profile.database = "postgres".to_string();
    }
    if profile.name.is_empty() {
        profile.name = format!("{}:{}", profile.host, profile.port);
    }
    if profile.user.is_empty() {
        notes.push(NOTE_NO_USER.to_string());
    }
    if profile.ssh.enabled && profile.ssh.user.is_empty() {
        notes.push(NOTE_SSH_NO_USER.to_string());
    }
    Some(Candidate { profile, group, notes, duplicate: false })
}

// ---------------------------------------------------------------- DBeaver

fn parse_dbeaver(root: &Value) -> Preview {
    let mut candidates = Vec::new();
    let mut skipped = 0;
    let connections = root.get("connections").and_then(Value::as_object).into_iter().flatten();
    for (_, conn) in connections.take(MAX_CONNECTIONS) {
        let engine = match text(conn, "provider") {
            "postgresql" => Engine::Postgres,
            "mongodb" => Engine::Mongodb,
            _ => {
                skipped += 1;
                continue;
            }
        };
        let empty = Value::Null;
        let cfg = conn.get("configuration").unwrap_or(&empty);
        let mut profile = blank_profile(text(conn, "name"), engine);
        profile.host = text(cfg, "host").to_string();
        if let Some(port) = port_of(cfg, "port") {
            profile.port = port;
        }
        profile.database = text(cfg, "database").to_string();
        // DBeaver guarda el usuario con las credenciales (cifradas); solo aparece aquí si no se guardaron.
        profile.user = text(cfg, "user").to_string();
        // El tipo «prod» de DBeaver se traduce a la marca de producción, que es la más prudente.
        profile.production = text(cfg, "type").eq_ignore_ascii_case("prod");
        let notes = Vec::new();
        if let Some(handler) = cfg.get("handlers").and_then(|h| h.get("ssh_tunnel")) {
            if flag(handler, "enabled") {
                let props = handler.get("properties").unwrap_or(&empty);
                profile.ssh.enabled = true;
                profile.ssh.host = text(props, "host").to_string();
                if let Some(port) = port_of(props, "port") {
                    profile.ssh.port = port;
                }
                profile.ssh.user = text(handler, "user").to_string();
                match text(props, "authType").to_ascii_uppercase().as_str() {
                    "PUBLIC_KEY" => {
                        let key = text(props, "keyPath");
                        if !key.is_empty() {
                            profile.ssh.key_path = Some(key.to_string());
                        }
                    }
                    "AGENT" => profile.ssh.use_agent = true,
                    _ => {}
                }
            }
        }
        let group = Some(text(conn, "folder").to_string()).filter(|f| !f.is_empty());
        if let Some(c) = finish(profile, group, notes) {
            candidates.push(c);
        }
    }
    Preview { source: "dbeaver".to_string(), candidates, skipped }
}

// ---------------------------------------------------------------- pgAdmin

fn parse_pgadmin(root: &Value) -> Preview {
    let mut candidates = Vec::new();
    let servers = root.get("Servers").and_then(Value::as_object).into_iter().flatten();
    for (_, server) in servers.take(MAX_CONNECTIONS) {
        let mut profile = blank_profile(text(server, "Name"), Engine::Postgres);
        profile.host = text(server, "Host").to_string();
        if let Some(port) = port_of(server, "Port") {
            profile.port = port;
        }
        profile.database = text(server, "MaintenanceDB").to_string();
        profile.user = text(server, "Username").to_string();
        let mut notes = Vec::new();
        match text(server, "SSLMode") {
            "require" => profile.ssl_mode = SslMode::Require,
            "verify-ca" | "verify-full" => profile.ssl_mode = SslMode::Verify,
            // `prefer` y `allow` caen a texto plano si el servidor no habla TLS; aquí se cifra siempre,
            // y si el servidor no lo admite la conexión falla en vez de enviar datos sin cifrar.
            "prefer" | "allow" => {
                profile.ssl_mode = SslMode::Require;
                notes.push(NOTE_SSL_PREFER.to_string());
            }
            _ => {}
        }
        let ca = text(server, "SSLRootCert");
        if !ca.is_empty() && profile.ssl_mode == SslMode::Verify {
            profile.ca_cert_path = Some(ca.to_string());
        }
        if flag(server, "UseSSHTunnel") {
            profile.ssh.enabled = true;
            profile.ssh.host = text(server, "TunnelHost").to_string();
            if let Some(port) = port_of(server, "TunnelPort") {
                profile.ssh.port = port;
            }
            profile.ssh.user = text(server, "TunnelUsername").to_string();
            let key = text(server, "TunnelIdentityFile");
            if !key.is_empty() {
                profile.ssh.key_path = Some(key.to_string());
            }
        }
        let group = Some(text(server, "Group").to_string()).filter(|g| !g.is_empty());
        if let Some(c) = finish(profile, group, notes) {
            candidates.push(c);
        }
    }
    Preview { source: "pgadmin".to_string(), candidates, skipped: 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Ejemplos inventados con el formato de cada herramienta. Las «contraseñas» son marcadores para
    // comprobar que nunca salen en el resultado.
    const DBEAVER: &str = r#"{
      "folders": {"Trabajo": {}},
      "connections": {
        "postgres-jdbc-1": {
          "provider": "postgresql", "driver": "postgres-jdbc", "name": "Staging", "folder": "Trabajo",
          "save-password": true,
          "configuration": {
            "host": "db.example.test", "port": "5433", "database": "shop", "type": "prod",
            "password": "LEAKED-PASSWORD-1",
            "handlers": {"ssh_tunnel": {"type": "tunnel", "enabled": true, "user": "deploy", "password": "LEAKED-SSH-1",
              "properties": {"host": "bastion.example.test", "port": 2222, "authType": "PUBLIC_KEY", "keyPath": "C:/keys/id_ed25519"}}}
          }
        },
        "mongodb-1": {
          "provider": "mongodb", "name": "Docs", "configuration": {"host": "mongo.example.test", "port": "27018", "user": "reader"}
        },
        "mysql-1": {"provider": "mysql", "name": "Legacy", "configuration": {"host": "m.example.test"}},
        "postgres-jdbc-2": {"provider": "postgresql", "name": "Sin host", "configuration": {}}
      }
    }"#;

    const PGADMIN: &str = r#"{"Servers": {
      "1": {"Name": "Local", "Group": "Servers", "Host": "localhost", "Port": 5432, "MaintenanceDB": "postgres",
            "Username": "postgres", "SSLMode": "prefer", "PassFile": "C:/secret/pgpass", "Password": "LEAKED-PASSWORD-2"},
      "2": {"Name": "Remoto", "Group": "Clientes", "Host": "10.0.0.5", "Port": "5432", "MaintenanceDB": "app",
            "Username": "ana", "SSLMode": "verify-full", "SSLRootCert": "C:/ca.pem",
            "UseSSHTunnel": 1, "TunnelHost": "jump.example.test", "TunnelPort": "22", "TunnelUsername": "ana",
            "TunnelAuthentication": 1, "TunnelIdentityFile": "C:/keys/id_rsa", "TunnelPassword": "LEAKED-SSH-2"}
    }}"#;

    fn parsed(text: &str) -> Preview {
        parse(text, &[]).unwrap()
    }

    #[test]
    fn reads_dbeaver_connections_and_skips_other_engines() {
        let p = parsed(DBEAVER);
        assert_eq!(p.source, "dbeaver");
        assert_eq!(p.skipped, 1);
        assert_eq!(p.candidates.len(), 2, "sin host no se importa");
        let pg = p.candidates.iter().find(|c| c.profile.name == "Staging").unwrap();
        assert_eq!(pg.profile.engine, Engine::Postgres);
        assert_eq!((pg.profile.host.as_str(), pg.profile.port), ("db.example.test", 5433));
        assert_eq!(pg.profile.database, "shop");
        assert!(pg.profile.production);
        assert!(pg.profile.read_only);
        assert_eq!(pg.group.as_deref(), Some("Trabajo"));
        assert!(pg.notes.contains(&NOTE_NO_USER.to_string()));
        let ssh = &pg.profile.ssh;
        assert!(ssh.enabled);
        assert_eq!((ssh.host.as_str(), ssh.port, ssh.user.as_str()), ("bastion.example.test", 2222, "deploy"));
        assert_eq!(ssh.key_path.as_deref(), Some("C:/keys/id_ed25519"));
        assert!(ssh.fingerprint.is_none());

        let mongo = p.candidates.iter().find(|c| c.profile.name == "Docs").unwrap();
        assert_eq!(mongo.profile.engine, Engine::Mongodb);
        assert_eq!(mongo.profile.port, 27018);
        assert_eq!(mongo.profile.user, "reader");
        assert!(!mongo.profile.production);
    }

    #[test]
    fn a_dbeaver_tunnel_that_used_the_agent_imports_as_agent_without_any_key_path() {
        let p = parsed(
            r#"{"connections": {"c": {"provider": "postgresql", "name": "Via agente",
              "configuration": {"host": "h", "handlers": {"ssh_tunnel": {"enabled": true, "user": "u",
              "properties": {"host": "b", "authType": "AGENT", "keyPath": "C:/no/se/usa"}}}}}}}"#,
        );
        let ssh = &p.candidates[0].profile.ssh;
        assert!(ssh.enabled && ssh.use_agent);
        assert!(ssh.key_path.is_none());
        assert!(p.candidates[0].notes.iter().all(|n| n != NOTE_SSH_NO_USER));
    }

    #[test]
    fn reads_pgadmin_servers_with_ssl_and_tunnel() {
        let p = parsed(PGADMIN);
        assert_eq!(p.source, "pgadmin");
        assert_eq!(p.candidates.len(), 2);
        let local = p.candidates.iter().find(|c| c.profile.name == "Local").unwrap();
        assert_eq!(local.profile.ssl_mode, SslMode::Require);
        assert!(local.notes.contains(&NOTE_SSL_PREFER.to_string()));
        assert!(!local.profile.ssh.enabled);
        let remote = p.candidates.iter().find(|c| c.profile.name == "Remoto").unwrap();
        assert_eq!(remote.profile.ssl_mode, SslMode::Verify);
        assert_eq!(remote.profile.ca_cert_path.as_deref(), Some("C:/ca.pem"));
        assert_eq!(remote.profile.port, 5432);
        assert_eq!(remote.group.as_deref(), Some("Clientes"));
        assert!(remote.profile.ssh.enabled);
        assert_eq!(remote.profile.ssh.key_path.as_deref(), Some("C:/keys/id_rsa"));
        assert_eq!(remote.profile.user, "ana");
        assert!(remote.notes.is_empty());
    }

    #[test]
    fn no_secret_ever_reaches_the_result() {
        for source in [DBEAVER, PGADMIN] {
            let json = serde_json::to_string(&parsed(source)).unwrap();
            assert!(!json.contains("LEAKED"), "{json}");
            assert!(!json.contains("pgpass"), "{json}");
        }
        for c in parsed(DBEAVER).candidates.iter().chain(parsed(PGADMIN).candidates.iter()) {
            assert!(c.profile.password.is_empty());
            assert!(c.profile.ssh.secret.is_empty());
            assert!(!c.profile.has_password && !c.profile.ssh.has_secret);
        }
    }

    #[test]
    fn marks_connections_that_already_exist() {
        let mut saved = blank_profile("otra", Engine::Postgres);
        saved.host = "LOCALHOST".into();
        saved.database = "postgres".into();
        saved.user = "postgres".into();
        let p = parse(PGADMIN, &[saved]).unwrap();
        assert!(p.candidates.iter().find(|c| c.profile.name == "Local").unwrap().duplicate);
        assert!(!p.candidates.iter().find(|c| c.profile.name == "Remoto").unwrap().duplicate);
    }

    #[test]
    fn rejects_other_files_without_echoing_their_content() {
        let err = parse("no es json LEAKED", &[]).unwrap_err();
        assert!(!err.contains("LEAKED"), "{err}");
        let err = parse(r#"{"otra": "cosa LEAKED"}"#, &[]).unwrap_err();
        assert!(err.contains("DBeaver") && !err.contains("LEAKED"), "{err}");
    }

    #[test]
    fn ignores_out_of_range_ports_and_empty_files() {
        let p = parsed(r#"{"Servers": {"1": {"Name": "x", "Host": "h", "Port": 70000}}}"#);
        assert_eq!(p.candidates[0].profile.port, 5432);
        assert!(parsed(r#"{"Servers": {}}"#).candidates.is_empty());
    }
}

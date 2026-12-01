//! Soporte para Redis: la familia clave-valor (`docs/MULTI-ENGINE.md`, paso 6).
//!
//! Redis no se parece al resto: no hay tablas ni documentos, sino claves con valores de varios tipos. Por eso tiene
//! sus propias pantallas (navegador de claves, visor por tipo y consola) y este módulo no comparte contrato con las
//! otras familias. Reglas que se mantienen: solo lectura al abrir, ventana de escritura de 10 minutos y confirmación
//! escrita en producción.
//!
//! Redis **no tiene solo lectura por sesión**: lo que hace la aplicación es un guardarraíl (ninguna orden de
//! escritura sale mientras la sesión esté en solo lectura). La barrera real es un usuario ACL restringido a lectura
//! (`+@read`).

pub mod admin;
pub mod browse;
pub mod bulk;
pub mod console;
pub mod help;
pub mod modules;
pub mod pubsub;
mod reply;
pub mod streams;
pub mod transfer;
pub mod write;

#[cfg(test)]
mod live_tests;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use redis::aio::MultiplexedConnection;
use redis::{
    AsyncConnectionConfig, Client, ConnectionAddr, ConnectionInfo, ErrorKind, FromRedisValue, IntoConnectionInfo,
    RedisConnectionInfo, TlsCertificates,
};

use crate::models::{ConnectionProfile, Engine, SslMode};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);

/// Cuánto dura la escritura habilitada, igual que en PostgreSQL y MongoDB.
pub const WRITE_WINDOW: Duration = Duration::from_secs(10 * 60);

/// Bases numeradas por omisión de Redis (`databases 16`); se usa si el usuario no puede leer la configuración.
pub const DEFAULT_DATABASES: u32 = 16;

/// Sesión de Redis abierta: una por conexión guardada, con una conexión de red por base numerada que se use.
/// (Una sola conexión compartida no sirve: `SELECT` cambiaría la base de todas las llamadas a la vez.)
pub struct KvSession {
    base: ConnectionInfo,
    tls: Option<TlsCertificates>,
    conns: tokio::sync::Mutex<HashMap<i64, MultiplexedConnection>>,
    /// El túnel SSH, si lo hay: mientras la sesión exista el puerto local reenvía al servidor.
    _tunnel: Option<crate::tunnel::Tunnel>,
    /// Suscripciones de Pub/Sub abiertas (cada una con su conexión aparte).
    pub(crate) pubsub: pubsub::Registry,
    pub production: bool,
    /// Base que se abre al conectar.
    pub default_db: i64,
    /// Lo que hay que escribir para habilitar la escritura en producción (`host:puerto`).
    pub label: String,
    /// Desde cuándo está habilitada la escritura (`None` = solo lectura). Vence sola pasada la ventana.
    write_since: Mutex<Option<Instant>>,
    write_window: Duration,
}

impl KvSession {
    /// ¿Se puede escribir ahora? Si la ventana venció, vuelve a solo lectura.
    pub fn writable(&self) -> bool {
        let mut since = self.write_since.lock().unwrap();
        match *since {
            Some(at) if at.elapsed() < self.write_window => true,
            Some(_) => {
                *since = None;
                false
            }
            None => false,
        }
    }

    pub fn set_writable(&self, enabled: bool) {
        *self.write_since.lock().unwrap() = if enabled { Some(Instant::now()) } else { None };
    }

    /// Falla con un mensaje claro si la sesión está en solo lectura.
    pub fn require_writable(&self) -> Result<(), String> {
        if self.writable() {
            Ok(())
        } else {
            Err("La sesión está en modo solo lectura. Habilita la escritura para hacer cambios.".to_string())
        }
    }

    /// Un cliente para una base numerada, con las mismas credenciales, TLS y túnel que el resto de la sesión.
    pub fn client(&self, db: i64) -> Result<Client, String> {
        if db < 0 {
            return Err("El número de base no es válido.".to_string());
        }
        let settings = self.base.redis_settings().clone().set_db(db);
        let info = self.base.clone().set_redis_settings(settings);
        match &self.tls {
            Some(certs) => Client::build_with_tls(info, certs.clone()),
            None => Client::open(info),
        }
        .map_err(|e| describe(&e))
    }

    /// La conexión de una base numerada; la abre la primera vez.
    pub async fn conn(&self, db: i64) -> Result<MultiplexedConnection, String> {
        if db < 0 {
            return Err("El número de base no es válido.".to_string());
        }
        let mut conns = self.conns.lock().await;
        if let Some(existing) = conns.get(&db) {
            return Ok(existing.clone());
        }
        let client = self.client(db)?;
        let config = AsyncConnectionConfig::new()
            .set_connection_timeout(Some(CONNECT_TIMEOUT))
            .set_response_timeout(Some(RESPONSE_TIMEOUT));
        let conn = client.get_multiplexed_async_connection_with_config(&config).await.map_err(|e| describe(&e))?;
        conns.insert(db, conn.clone());
        Ok(conn)
    }

    /// Ejecuta una orden en una base. Si la conexión se cayó, la olvida para que la siguiente llamada reconecte.
    pub async fn run<T: FromRedisValue>(&self, db: i64, cmd: &redis::Cmd) -> Result<T, String> {
        let mut conn = self.conn(db).await?;
        match cmd.query_async::<T>(&mut conn).await {
            Ok(value) => Ok(value),
            Err(e) => {
                if e.is_connection_dropped() || e.is_io_error() || e.is_timeout() {
                    self.conns.lock().await.remove(&db);
                }
                Err(describe(&e))
            }
        }
    }

    /// Lo mismo con una tubería: varias órdenes en un solo viaje.
    pub async fn run_pipeline<T: FromRedisValue>(&self, db: i64, pipe: &redis::Pipeline) -> Result<T, String> {
        let mut conn = self.conn(db).await?;
        match pipe.query_async::<T>(&mut conn).await {
            Ok(value) => Ok(value),
            Err(e) => {
                if e.is_connection_dropped() || e.is_io_error() || e.is_timeout() {
                    self.conns.lock().await.remove(&db);
                }
                Err(describe(&e))
            }
        }
    }
}

/// Una clave tal como llega de la interfaz: texto, o los bytes en hexadecimal cuando el nombre no es UTF-8.
/// Así se puede abrir y editar cualquier clave sin que un nombre con sustituciones apunte a otra.
#[derive(Clone, Debug, serde::Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum KvKey {
    Text(String),
    Hex { hex: String },
}

impl KvKey {
    pub fn bytes(&self) -> Result<Vec<u8>, String> {
        match self {
            KvKey::Text(text) => Ok(text.as_bytes().to_vec()),
            KvKey::Hex { hex } => hex_decode(hex),
        }
    }
}

/// Bytes en hexadecimal compacto (`6162ff`).
pub fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Lee hexadecimal con o sin espacios (`DE AD be ef`). Lanza un error legible si no es válido.
pub fn hex_decode(text: &str) -> Result<Vec<u8>, String> {
    let digits: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    if digits.len() % 2 != 0 {
        return Err("El hexadecimal debe tener un número par de dígitos.".to_string());
    }
    digits
        .chunks(2)
        .map(|pair| {
            let byte: String = pair.iter().collect();
            u8::from_str_radix(&byte, 16).map_err(|_| format!("«{byte}» no es hexadecimal."))
        })
        .collect()
}

/// Explica los fallos de TLS (certificado del servidor no verificable, certificado de cliente exigido o rechazado).
/// Devuelve `None` si el texto no es de TLS. Solo usa el texto del error de la librería: nunca contenido de archivos.
pub fn tls_problem(text: &str) -> Option<String> {
    if text.contains("invalid peer certificate") {
        let reason = if text.contains("UnknownIssuer") {
            "la CA que lo firmó no es de confianza: indica el certificado de la CA, o usa «Cifrado sin verificar» si es una red de confianza"
        } else if text.contains("not valid for name") {
            "no es válido para el nombre con el que te conectas (usa el nombre que figura en el certificado)"
        } else if text.contains("Expired") {
            "está caducado"
        } else if text.contains("NotValidYet") {
            "todavía no es válido (revisa la fecha del equipo)"
        } else {
            "no se pudo verificar"
        };
        return Some(format!("El certificado TLS del servidor no es de confianza: {reason}. ({text})"));
    }
    if text.contains("CertificateRequired") {
        return Some("El servidor exige un certificado de cliente (TLS mutuo): indica el certificado y la clave del cliente.".to_string());
    }
    if text.contains("BadCertificate") || text.contains("UnknownCA") || text.contains("CertificateUnknown") {
        return Some(format!("El servidor rechazó el certificado del cliente. ({text})"));
    }
    None
}

/// Mensaje legible de un error de Redis. Nunca incluye la contraseña (el cliente no la repite en sus errores).
pub fn describe(e: &redis::RedisError) -> String {
    let detail = e.detail().unwrap_or_default().to_string();
    match e.kind() {
        ErrorKind::AuthenticationFailed => "Redis rechazó el usuario o la contraseña.".to_string(),
        ErrorKind::Server(server) if format!("{server:?}").contains("NoPerm") => {
            format!("Redis no permite esta operación a este usuario (ACL): {detail}")
        }
        _ if e.is_timeout() => "Redis tardó demasiado en responder.".to_string(),
        _ if e.is_connection_refusal() => "No se pudo conectar con Redis: conexión rechazada. Revisa el host y el puerto.".to_string(),
        _ if e.is_io_error() || e.is_connection_dropped() => {
            let text = e.to_string();
            tls_problem(&text).unwrap_or_else(|| format!("No se pudo hablar con Redis: {text}"))
        }
        _ => format!("Error de Redis: {e}"),
    }
}

/// Lo máximo que se lee de un archivo PEM (un certificado o una clave ocupan unos pocos KB).
const MAX_PEM_BYTES: u64 = 256 * 1024;

fn read_pem(path: &str, what: &str) -> Result<Vec<u8>, String> {
    let path = PathBuf::from(path.trim());
    let meta = std::fs::metadata(&path).map_err(|_| format!("No se pudo leer {what} ({}).", path.display()))?;
    if !meta.is_file() || meta.len() > MAX_PEM_BYTES {
        return Err(format!("{} no es un archivo PEM válido ({}).", capitalize(what), path.display()));
    }
    std::fs::read(&path).map_err(|_| format!("No se pudo leer {what} ({}).", path.display()))
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
}

/// Certificado y clave del cliente: los dos o ninguno. El contenido de la clave nunca sale en un error.
fn client_identity(settings: &crate::models::RedisSettings) -> Result<Option<redis::ClientTlsConfig>, String> {
    let cert = settings.client_cert_path.as_deref().map(str::trim).filter(|p| !p.is_empty());
    let key = settings.client_key_path.as_deref().map(str::trim).filter(|p| !p.is_empty());
    match (cert, key) {
        (None, None) => Ok(None),
        (Some(cert), Some(key)) => Ok(Some(redis::ClientTlsConfig {
            client_cert: read_pem(cert, "el certificado del cliente")?,
            client_key: read_pem(key, "la clave del cliente")?,
        })),
        _ => Err("Para TLS mutuo hacen falta el certificado y la clave del cliente (los dos).".to_string()),
    }
}

/// Dirección, credenciales y TLS del perfil (la base se pone al abrir cada conexión). `local` es el puerto del túnel SSH,
/// si lo hay: se conecta a `127.0.0.1:<puerto>` en vez de al servidor.
fn build_info(profile: &ConnectionProfile, local: Option<u16>) -> Result<(ConnectionInfo, Option<TlsCertificates>), String> {
    if profile.engine != Engine::Redis {
        return Err("La conexión no es de Redis.".to_string());
    }
    if profile.ssh.enabled && local.is_none() {
        return Err("Esta conexión usa un túnel SSH: se abre al conectar.".to_string());
    }
    if profile.ssh.enabled && profile.ssl_mode == SslMode::Verify {
        return Err(
            "Con un túnel SSH no se puede verificar el certificado TLS del servidor (se conecta a un puerto local). \
             El túnel ya cifra y autentica el trayecto: elige «Desactivado» o «Cifrado sin verificar»."
                .to_string(),
        );
    }
    let host = profile.host.trim();
    if host.is_empty() || host.contains(char::is_whitespace) || host.contains('/') {
        return Err("El host de Redis no es válido.".to_string());
    }
    if profile.port == 0 {
        return Err("El puerto de Redis no es válido.".to_string());
    }

    // Con túnel se conecta al puerto local; el host real solo sirve de etiqueta y para validar lo escrito.
    let (connect_host, connect_port) = match local {
        Some(port) => ("127.0.0.1".to_string(), port),
        None => (host.to_string(), profile.port),
    };
    let mut root_cert = None;
    let addr = match profile.ssl_mode {
        SslMode::Disable => ConnectionAddr::Tcp(connect_host, connect_port),
        SslMode::Require => ConnectionAddr::TcpTls { host: connect_host, port: connect_port, insecure: true, tls_params: None },
        SslMode::Verify => {
            if let Some(path) = profile.ca_cert_path.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
                root_cert = Some(read_pem(path, "el certificado de la CA")?);
            }
            ConnectionAddr::TcpTls { host: host.to_string(), port: profile.port, insecure: false, tls_params: None }
        }
    };
    // TLS mutuo: el cliente se identifica con su certificado (solo si hay cifrado).
    let client_tls = if profile.ssl_mode == SslMode::Disable { None } else { client_identity(&profile.redis)? };
    let certs = (root_cert.is_some() || client_tls.is_some()).then_some(TlsCertificates { client_tls, root_cert });

    let mut settings = RedisConnectionInfo::default().set_lib_name("hyrax-studio", env!("CARGO_PKG_VERSION"));
    if !profile.user.trim().is_empty() {
        settings = settings.set_username(profile.user.trim());
    }
    if !profile.password.is_empty() {
        settings = settings.set_password(&profile.password);
    }
    let info = addr.into_connection_info().map_err(|e| describe(&e))?.set_redis_settings(settings);
    Ok((info, certs))
}

/// Abre la sesión sin túnel (no hace ninguna orden: la primera conexión de red se abre al usarla).
pub fn session(profile: &ConnectionProfile) -> Result<KvSession, String> {
    build_session(profile, None, None)
}

/// Abre la sesión; si el perfil usa túnel SSH, lo abre primero (la huella del servidor SSH debe estar fijada).
pub async fn open(profile: &ConnectionProfile) -> Result<KvSession, String> {
    if !profile.ssh.enabled {
        return session(profile);
    }
    // Se valida todo lo que no necesita red antes de abrir el túnel.
    build_info(profile, Some(0))?;
    let tunnel = crate::tunnel::open(&profile.ssh, profile.host.trim(), profile.port).await?;
    let port = tunnel.local_port;
    build_session(profile, Some(port), Some(tunnel))
}

fn build_session(profile: &ConnectionProfile, local: Option<u16>, tunnel: Option<crate::tunnel::Tunnel>) -> Result<KvSession, String> {
    let (base, tls) = build_info(profile, local)?;
    Ok(KvSession {
        base,
        tls,
        conns: tokio::sync::Mutex::new(HashMap::new()),
        _tunnel: tunnel,
        pubsub: pubsub::Registry::default(),
        production: profile.production,
        default_db: i64::from(profile.redis.db),
        label: format!("{}:{}", profile.host.trim(), profile.port),
        write_since: Mutex::new(None),
        write_window: WRITE_WINDOW,
    })
}

/// Datos del servidor: nombre y versión (`INFO server` no escribe nada).
pub async fn version(session: &KvSession) -> Result<String, String> {
    let info: String = session.run(session.default_db, redis::cmd("INFO").arg("server")).await?;
    Ok(parse_version(&info))
}

/// «Redis 7.2.4» o «Valkey 8.0.1» a partir del texto de `INFO server`.
pub fn parse_version(info: &str) -> String {
    let field = |name: &str| {
        info.lines()
            .find_map(|l| l.strip_prefix(name).and_then(|rest| rest.strip_prefix(':')))
            .map(|v| v.trim().to_string())
    };
    let name = match field("server_name").as_deref() {
        Some("valkey") => "Valkey",
        _ => "Redis",
    };
    format!("{name} {}", field("redis_version").unwrap_or_else(|| "desconocida".to_string()))
}

/// Conecta, comprueba que el servidor responde y devuelve su versión.
pub async fn test(profile: &ConnectionProfile) -> Result<String, String> {
    version(&open(profile).await?).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(ssl: SslMode, ca: Option<&str>) -> ConnectionProfile {
        let mut p: ConnectionProfile = serde_json::from_str(
            r#"{"id":"r","name":"r","host":"localhost","port":6379,"database":"","user":"","engine":"redis"}"#,
        )
        .unwrap();
        p.ssl_mode = ssl;
        p.ca_cert_path = ca.map(String::from);
        p
    }

    #[test]
    fn refuses_non_redis_profiles_ssh_tunnels_and_bad_hosts() {
        let mut p = profile(SslMode::Disable, None);
        p.engine = Engine::Postgres;
        assert!(session(&p).err().unwrap().contains("no es de Redis"));

        // Con túnel SSH la sesión se abre con `open` (el túnel va primero); `session` solo sirve sin túnel.
        let mut p = profile(SslMode::Disable, None);
        p.ssh.enabled = true;
        assert!(session(&p).err().unwrap().contains("túnel SSH"));
        // Con túnel no se puede verificar el certificado: se explica antes de abrir nada.
        p.ssl_mode = SslMode::Verify;
        assert!(build_info(&p, Some(2222)).err().unwrap().contains("verificar el certificado"));
        // Cifrado sin verificar y sin cifrar sí se admiten, y se conectan al puerto local del túnel.
        for mode in [SslMode::Disable, SslMode::Require] {
            p.ssl_mode = mode;
            let (info, _) = build_info(&p, Some(2222)).unwrap();
            assert!(info.addr().to_string().contains("127.0.0.1:2222"), "{}", info.addr());
        }

        for bad in ["", "  ", "host con espacio", "a/b"] {
            let mut p = profile(SslMode::Disable, None);
            p.host = bad.to_string();
            assert!(session(&p).err().unwrap().contains("host"), "{bad:?}");
        }
        let mut p = profile(SslMode::Disable, None);
        p.port = 0;
        assert!(session(&p).err().unwrap().contains("puerto"));
    }

    #[test]
    fn tls_failures_are_explained_in_plain_words() {
        let unknown = tls_problem("invalid peer certificate: UnknownIssuer").unwrap();
        assert!(unknown.contains("CA que lo firmó no es de confianza") && unknown.contains("UnknownIssuer"), "{unknown}");
        let name = tls_problem("invalid peer certificate: certificate not valid for name \"127.0.0.1\"; certificate is only valid for DnsName(\"localhost\")").unwrap();
        assert!(name.contains("nombre con el que te conectas") && name.contains("localhost"), "{name}");
        assert!(tls_problem("invalid peer certificate: Expired").unwrap().contains("caducado"));
        assert!(tls_problem("received fatal alert: CertificateRequired").unwrap().contains("TLS mutuo"));
        assert!(tls_problem("received fatal alert: BadCertificate").unwrap().contains("rechazó el certificado del cliente"));
        assert_eq!(tls_problem("Connection reset by peer"), None);
    }

    #[test]
    fn mutual_tls_needs_both_files_and_never_leaks_their_content() {
        let dir = std::env::temp_dir().join(format!("hyrax-mtls-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cert = dir.join("client.pem");
        let key = dir.join("client.key");
        std::fs::write(&cert, "CERTIFICADO-DE-PRUEBA").unwrap();
        std::fs::write(&key, "CLAVE-PRIVADA-SECRETA").unwrap();
        let with = |c: Option<&std::path::Path>, k: Option<&std::path::Path>, mode: SslMode| {
            let mut p = profile(mode, None);
            p.redis.client_cert_path = c.map(|p| p.to_string_lossy().into_owned());
            p.redis.client_key_path = k.map(|p| p.to_string_lossy().into_owned());
            build_info(&p, None).map(|(_, certs)| certs.is_some())
        };
        // Los dos archivos: se usa la identidad del cliente. Solo uno: se pide el otro.
        assert_eq!(with(Some(&cert), Some(&key), SslMode::Require), Ok(true));
        assert_eq!(with(Some(&cert), Some(&key), SslMode::Verify), Ok(true));
        assert!(with(Some(&cert), None, SslMode::Require).unwrap_err().contains("los dos"));
        assert!(with(None, Some(&key), SslMode::Require).unwrap_err().contains("los dos"));
        assert_eq!(with(None, None, SslMode::Require), Ok(false));
        // Sin cifrado no hay a quién identificarse: se ignora (y no se leen los archivos).
        assert_eq!(with(Some(&cert), Some(&key), SslMode::Disable), Ok(false));
        // Un archivo que no existe o es una carpeta se explica con la ruta, nunca con contenido.
        let missing = dir.join("no-existe.pem");
        let error = with(Some(&missing), Some(&key), SslMode::Require).unwrap_err();
        assert!(error.contains("certificado del cliente") && error.contains("no-existe.pem"), "{error}");
        assert!(with(Some(&dir), Some(&key), SslMode::Require).unwrap_err().contains("no es un archivo PEM"));
        for text in [&error] {
            assert!(!text.contains("CLAVE-PRIVADA-SECRETA") && !text.contains("CERTIFICADO-DE-PRUEBA"));
        }
        // Un archivo enorme se rechaza sin leerlo entero.
        let big = dir.join("big.pem");
        std::fs::write(&big, vec![b'a'; (MAX_PEM_BYTES + 1) as usize]).unwrap();
        assert!(with(Some(&big), Some(&key), SslMode::Require).unwrap_err().contains("no es un archivo PEM"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_missing_ca_file_is_reported_before_connecting() {
        let p = profile(SslMode::Verify, Some("C:/no/existe/ca.pem"));
        assert!(session(&p).err().unwrap().contains("certificado de la CA"));
        // Sin CA propia se usan las entidades de confianza del sistema.
        assert!(session(&profile(SslMode::Verify, None)).is_ok());
        assert!(session(&profile(SslMode::Require, None)).is_ok());
    }

    #[test]
    fn credentials_and_the_database_come_from_the_profile() {
        let mut p = profile(SslMode::Disable, None);
        p.user = "  lector ".into();
        p.password = "S3CRETO".into();
        p.redis.db = 4;
        let s = session(&p).unwrap();
        assert_eq!(s.default_db, 4);
        assert_eq!(s.label, "localhost:6379");
        let settings = s.base.redis_settings();
        assert_eq!(settings.username(), Some("lector"));
        assert_eq!(settings.password(), Some("S3CRETO"));
        // La contraseña nunca aparece en los textos de depuración ni en la etiqueta de confirmación.
        assert!(!s.label.contains("S3CRETO"));
    }

    #[test]
    fn the_write_window_opens_and_expires() {
        let s = session(&profile(SslMode::Disable, None)).unwrap();
        assert!(!s.writable());
        assert!(s.require_writable().unwrap_err().contains("solo lectura"));
        s.set_writable(true);
        assert!(s.writable() && s.require_writable().is_ok());
        s.set_writable(false);
        assert!(!s.writable());

        let expired = KvSession { write_window: Duration::ZERO, ..session(&profile(SslMode::Disable, None)).unwrap() };
        expired.set_writable(true);
        assert!(!expired.writable(), "una ventana de 0 s vence al instante");
        assert!(expired.write_since.lock().unwrap().is_none(), "y vuelve a solo lectura");
    }

    #[test]
    fn keys_arrive_as_text_or_as_hex_and_hex_round_trips() {
        let text: KvKey = serde_json::from_str(r#""user:1""#).unwrap();
        assert_eq!(text.bytes().unwrap(), b"user:1");
        let hex: KvKey = serde_json::from_str(r#"{"hex":"6b ff 78"}"#).unwrap();
        assert_eq!(hex.bytes().unwrap(), vec![b'k', 0xFF, b'x']);
        assert_eq!(hex_encode(&[b'k', 0xFF, b'x']), "6bff78");
        assert_eq!(hex_decode(&hex_encode(&[0, 1, 254, 255])).unwrap(), vec![0, 1, 254, 255]);
        assert!(hex_decode("abc").unwrap_err().contains("par"));
        assert!(hex_decode("zz").unwrap_err().contains("no es hexadecimal"));
        assert!(KvKey::Hex { hex: "xyz1".into() }.bytes().is_err());
        assert_eq!(hex_decode("").unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn the_version_names_redis_or_valkey() {
        assert_eq!(parse_version("# Server\r\nredis_version:7.2.4\r\nredis_mode:standalone\r\n"), "Redis 7.2.4");
        assert_eq!(parse_version("redis_version:7.2.4\nserver_name:valkey\nserver_version:8.0.1"), "Valkey 7.2.4");
        assert_eq!(parse_version("nada"), "Redis desconocida");
    }

    #[tokio::test]
    async fn a_port_without_a_server_fails_with_a_clear_message() {
        let mut p = profile(SslMode::Disable, None);
        p.host = "127.0.0.1".into();
        p.port = 1;
        let error = test(&p).await.unwrap_err();
        assert!(error.contains("Redis"), "{error}");
    }
}

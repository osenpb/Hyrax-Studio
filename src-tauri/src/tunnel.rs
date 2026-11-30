//! Túnel SSH (reenvío local de puertos) para llegar a un Postgres que no es accesible directamente.
//!
//! La clave del servidor SSH no se acepta a ciegas: se fija en el perfil por su huella SHA-256. La primera
//! vez la conexión falla con `HYRAX_SSH_UNKNOWN_KEY:<huella>` para que el usuario la confirme; si luego
//! cambia, falla con `HYRAX_SSH_CHANGED_KEY:<huella>`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::{self, Handler};
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::agent::AgentIdentity;
use russh::keys::{self, HashAlg, PrivateKeyWithHashAlg, PublicKey};
use tokio::net::TcpListener;
use tokio::task::{JoinHandle, JoinSet};

use crate::models::SshSettings;

pub const UNKNOWN_KEY: &str = "HYRAX_SSH_UNKNOWN_KEY";
pub const CHANGED_KEY: &str = "HYRAX_SSH_CHANGED_KEY";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const PROBE_WINDOW: Duration = Duration::from_millis(500);
const AGENT_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// Cuántas identidades del agente se ofrecen como máximo: los servidores cuentan cada intento fallido
/// (`MaxAuthTries`, 6 por omisión) y ofrecer todas las claves además revela cuáles tiene el usuario.
const MAX_AGENT_IDENTITIES: usize = 5;
/// Agente de OpenSSH para Windows (el servicio `ssh-agent`).
#[cfg(windows)]
const OPENSSH_AGENT_PIPE: &str = r"\\.\pipe\openssh-ssh-agent";

type DynAgent = AgentClient<Box<dyn AgentStream + Send + Unpin + 'static>>;

/// Mientras exista, el puerto local reenvía al servidor; al soltarlo se cierra todo.
pub struct Tunnel {
    pub local_port: u16,
    task: JoinHandle<()>,
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Verifier {
    expected: Option<String>,
    seen: Arc<Mutex<Option<String>>>,
}

impl Handler for Verifier {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKey) -> Result<bool, Self::Error> {
        let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
        *self.seen.lock().unwrap() = Some(fingerprint.clone());
        Ok(self.expected.as_deref() == Some(fingerprint.as_str()))
    }
}

/// Mensaje de error cuando el servidor rechazó nuestra comprobación de la clave.
fn host_key_error(expected: &Option<String>, seen: &Option<String>) -> Option<String> {
    let seen = seen.as_ref()?;
    match expected {
        Some(e) if e == seen => None,
        Some(_) => Some(format!("{CHANGED_KEY}:{seen}")),
        None => Some(format!("{UNKNOWN_KEY}:{seen}")),
    }
}

/// Expande un `~` inicial (como en `~/.ssh/id_ed25519`) con la carpeta personal del usuario.
fn expand_home(path: &str) -> String {
    let rest = match path.strip_prefix('~') {
        Some(r) if r.is_empty() || r.starts_with('/') || r.starts_with('\\') => r,
        _ => return path.to_string(),
    };
    match std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        Ok(home) => format!("{}{rest}", home.trim_end_matches(['/', '\\'])),
        Err(_) => path.to_string(),
    }
}

/// Descifrar una clave (KDF) es costoso: se hace fuera de los hilos del runtime asíncrono.
async fn load_key(path: &str, passphrase: Option<String>) -> Result<keys::PrivateKey, String> {
    let path = expand_home(path);
    let shown = path.clone();
    tokio::task::spawn_blocking(move || keys::load_secret_key(&path, passphrase.as_deref()))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| match e {
            keys::Error::IO(io) => format!("No se pudo leer el archivo de la clave privada SSH ({shown}): {io}."),
            other => format!("No se pudo usar la clave privada SSH ({shown}): {other}. Si tiene frase de contraseña, indícala."),
        })
}

/// Conecta con el agente del sistema: en Windows, la tubería del servicio `ssh-agent` de OpenSSH y, si no está,
/// Pageant; en otros sistemas, `SSH_AUTH_SOCK`. No se reenvía el agente al servidor remoto.
async fn connect_agent() -> Result<DynAgent, String> {
    let none = || {
        "No se encontró un agente SSH en ejecución (ni el servicio ssh-agent de OpenSSH ni Pageant). Inicia uno y carga tu clave con ssh-add."
            .to_string()
    };
    #[cfg(windows)]
    {
        if let Ok(Ok(client)) =
            tokio::time::timeout(AGENT_CONNECT_TIMEOUT, AgentClient::connect_named_pipe(std::ffi::OsString::from(OPENSSH_AGENT_PIPE)))
                .await
        {
            return Ok(client.dynamic());
        }
        if let Ok(Ok(client)) = tokio::time::timeout(AGENT_CONNECT_TIMEOUT, AgentClient::connect_pageant()).await {
            return Ok(client.dynamic());
        }
        Err(none())
    }
    #[cfg(unix)]
    {
        match tokio::time::timeout(AGENT_CONNECT_TIMEOUT, AgentClient::connect_env()).await {
            Ok(Ok(client)) => Ok(client.dynamic()),
            _ => Err(none()),
        }
    }
    #[cfg(not(any(windows, unix)))]
    {
        Err(none())
    }
}

/// Elige qué claves públicas del agente se ofrecen al servidor: solo claves simples (los certificados
/// OpenSSH no se admiten todavía), filtradas por huella o comentario si el perfil lo pide, y con tope.
fn pick_identities(all: Vec<AgentIdentity>, wanted: Option<&str>) -> Result<Vec<PublicKey>, String> {
    let mut certificates = 0;
    let mut keys = Vec::new();
    for identity in all {
        match identity {
            AgentIdentity::PublicKey { key, comment } => keys.push((key, comment)),
            _ => certificates += 1,
        }
    }
    let wanted = wanted.map(str::trim).filter(|w| !w.is_empty());
    if let Some(wanted) = wanted {
        keys.retain(|(key, comment)| key.fingerprint(HashAlg::Sha256).to_string() == wanted || comment == wanted);
        if keys.is_empty() {
            return Err(format!("El agente SSH no tiene ninguna identidad con la huella o el comentario «{wanted}»."));
        }
    }
    if keys.is_empty() {
        return Err(if certificates > 0 {
            "El agente SSH solo tiene certificados, que Hyrax todavía no admite.".to_string()
        } else {
            "El agente SSH no tiene claves cargadas. Cárgala con ssh-add.".to_string()
        });
    }
    keys.truncate(MAX_AGENT_IDENTITIES);
    Ok(keys.into_iter().map(|(key, _)| key).collect())
}

/// Firma con el agente. Es un tipo concreto (y no el `AgentClient` genérico de russh) porque con el genérico el
/// compilador no logra probar que el futuro de la autenticación es `Send` dentro de un comando de Tauri.
struct AgentSigner(DynAgent);

impl russh::Signer for AgentSigner {
    type Error = russh::AgentAuthError;

    fn auth_sign(
        &mut self,
        key: &AgentIdentity,
        hash_alg: Option<HashAlg>,
        to_sign: Vec<u8>,
    ) -> impl std::future::Future<Output = Result<Vec<u8>, Self::Error>> + Send {
        let key = key.clone();
        async move { self.0.sign_request(&key, hash_alg, to_sign).await.map_err(Into::into) }
    }
}

/// La clave privada se queda en el agente: aquí solo se le pide firmar el desafío del servidor.
async fn authenticate_with_agent(
    handle: &mut client::Handle<Verifier>,
    user: String,
    wanted: Option<String>,
    agent: Option<DynAgent>,
) -> Result<client::AuthResult, String> {
    let mut agent = AgentSigner(match agent {
        Some(agent) => agent,
        None => connect_agent().await?,
    });
    let identities = agent
        .0
        .request_identities()
        .await
        .map_err(|_| "El agente SSH no respondió a la lista de identidades.".to_string())?;
    let mut last = None;
    for key in pick_identities(identities, wanted.as_deref())? {
        let hash = if key.algorithm().is_rsa() {
            handle.best_supported_rsa_hash().await.map_err(|e| format!("Error SSH: {e}"))?.flatten()
        } else {
            None
        };
        let result = handle
            .authenticate_publickey_with(user.clone(), key, hash, &mut agent)
            .await
            .map_err(|e| format!("Error SSH al autenticar con el agente: {e}"))?;
        if result.success() {
            return Ok(result);
        }
        last = Some(result);
    }
    // `pick_identities` nunca devuelve una lista vacía, así que siempre hubo al menos un intento.
    last.ok_or_else(|| unreachable!())
}

fn validate(ssh: &SshSettings) -> Result<(), String> {
    if ssh.host.trim().is_empty() {
        return Err("Falta el host del servidor SSH.".to_string());
    }
    if ssh.user.trim().is_empty() {
        return Err("Falta el usuario del servidor SSH.".to_string());
    }
    Ok(())
}

pub async fn open(ssh: &SshSettings, target_host: &str, target_port: u16) -> Result<Tunnel, String> {
    open_with(ssh, target_host, target_port, None).await
}

/// `agent` solo lo usan las pruebas, para no tocar el agente real del usuario.
async fn open_with(
    ssh: &SshSettings,
    target_host: &str,
    target_port: u16,
    agent: Option<DynAgent>,
) -> Result<Tunnel, String> {
    validate(ssh)?;
    let port = if ssh.port == 0 { 22 } else { ssh.port };
    let expected = ssh.fingerprint.clone().filter(|f| !f.trim().is_empty());
    let seen = Arc::new(Mutex::new(None));

    let config = Arc::new(client::Config {
        keepalive_interval: Some(Duration::from_secs(30)),
        keepalive_max: 3,
        ..Default::default()
    });
    let verifier = Verifier { expected: expected.clone(), seen: seen.clone() };
    let connecting = client::connect(config, (ssh.host.trim(), port), verifier);
    let mut handle = match tokio::time::timeout(CONNECT_TIMEOUT, connecting).await {
        Err(_) => return Err(format!("Tiempo agotado al conectar con el servidor SSH {}:{port}.", ssh.host.trim())),
        Ok(Err(e)) => {
            let seen = seen.lock().unwrap().clone();
            return Err(host_key_error(&expected, &seen)
                .unwrap_or_else(|| format!("No se pudo conectar con el servidor SSH {}:{port}: {e}", ssh.host.trim())));
        }
        Ok(Ok(handle)) => handle,
    };

    let secret = (!ssh.secret.is_empty()).then_some(ssh.secret.clone());
    let key = match ssh.key_path.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
        Some(path) if !ssh.use_agent => Some(load_key(path, secret.clone()).await?),
        _ => None,
    };
    let user = ssh.user.trim().to_string();
    let authenticating = async {
        if ssh.use_agent {
            return authenticate_with_agent(&mut handle, user.clone(), ssh.agent_identity.clone(), agent).await;
        }
        match key {
            Some(key) => {
                let hash = handle
                    .best_supported_rsa_hash()
                    .await
                    .map_err(|e| format!("Error SSH: {e}"))?
                    .flatten();
                handle
                    .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                    .await
                    .map_err(|e| format!("Error SSH al autenticar: {e}"))
            }
            None => handle
                .authenticate_password(user, secret.unwrap_or_default())
                .await
                .map_err(|e| format!("Error SSH al autenticar: {e}")),
        }
    };
    let result = tokio::time::timeout(CONNECT_TIMEOUT, authenticating)
        .await
        .map_err(|_| "Tiempo agotado al autenticar en el servidor SSH (si el agente pide confirmación, acéptala).".to_string())??;
    if !result.success() {
        return Err("El servidor SSH rechazó las credenciales.".to_string());
    }

    // Se comprueba ya que el servidor permite el reenvío hacia Postgres, para dar el motivo real
    // (reenvío deshabilitado, destino inalcanzable…) en vez de un "conexión cerrada" genérico.
    let probe = tokio::time::timeout(
        CONNECT_TIMEOUT,
        handle.channel_open_direct_tcpip(target_host, target_port as u32, "127.0.0.1", 0),
    )
    .await
    .map_err(|_| format!("Tiempo agotado al pedir al servidor SSH el reenvío hacia {target_host}:{target_port}."))?
    .map_err(|e| {
        format!("El servidor SSH no pudo reenviar hacia {target_host}:{target_port}: {e}. Revisa el host y el puerto de Postgres (vistos desde el servidor SSH) y que AllowTcpForwarding esté permitido.")
    })?;
    // Algunos servidores confirman el canal y lo cierran después si el destino no responde: Postgres no
    // habla primero, así que cualquier cierre en este instante significa que el reenvío no funciona.
    let mut probe = probe;
    if let Ok(msg) = tokio::time::timeout(PROBE_WINDOW, probe.wait()).await {
        if matches!(msg, None | Some(russh::ChannelMsg::Eof) | Some(russh::ChannelMsg::Close)) {
            return Err(format!(
                "El servidor SSH abrió el reenvío hacia {target_host}:{target_port} pero lo cerró de inmediato: el destino no responde o el reenvío está restringido. Revisa el host y el puerto de Postgres (vistos desde el servidor SSH)."
            ));
        }
    }
    let _ = probe.close().await;

    // Solo loopback: el túnel no debe quedar expuesto a la red.
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| format!("No se pudo abrir el puerto local del túnel: {e}"))?;
    let local_port = listener.local_addr().map_err(|e| e.to_string())?.port();

    let handle = Arc::new(handle);
    let target_host = target_host.to_string();
    let task = tokio::spawn(async move {
        let mut forwards = JoinSet::new();
        loop {
            let Ok((mut socket, peer)) = listener.accept().await else { break };
            let handle = handle.clone();
            let target_host = target_host.clone();
            forwards.spawn(async move {
                let Ok(channel) = handle
                    .channel_open_direct_tcpip(target_host, target_port as u32, peer.ip().to_string(), peer.port() as u32)
                    .await
                else {
                    return;
                };
                let mut stream = channel.into_stream();
                let _ = tokio::io::copy_bidirectional(&mut socket, &mut stream).await;
            });
        }
    });

    Ok(Tunnel { local_port, task })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_key_is_reported_with_its_fingerprint() {
        let seen = Some("SHA256:abc".to_string());
        assert_eq!(host_key_error(&None, &seen).as_deref(), Some("HYRAX_SSH_UNKNOWN_KEY:SHA256:abc"));
    }

    #[test]
    fn changed_key_is_reported_as_a_possible_attack_not_as_unknown() {
        let seen = Some("SHA256:new".to_string());
        let expected = Some("SHA256:old".to_string());
        assert_eq!(host_key_error(&expected, &seen).as_deref(), Some("HYRAX_SSH_CHANGED_KEY:SHA256:new"));
    }

    #[test]
    fn matching_key_is_not_an_error_and_no_key_seen_means_a_network_error() {
        let fp = Some("SHA256:same".to_string());
        assert_eq!(host_key_error(&fp, &fp), None);
        assert_eq!(host_key_error(&None, &None), None);
    }

    #[test]
    fn tilde_is_expanded_only_at_the_start_of_a_path() {
        let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap();
        let home = home.trim_end_matches(['/', '\\']).to_string();
        assert_eq!(expand_home("~/.ssh/id"), format!("{home}/.ssh/id"));
        assert_eq!(expand_home("~"), home);
        assert_eq!(expand_home("C:/x/~/y"), "C:/x/~/y");
        assert_eq!(expand_home("~otro/x"), "~otro/x");
    }

    // Claves públicas de prueba (las privadas no existen en el repositorio).
    const KEY_A: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAINGmjLwqaJBLDcupZNIyPq6oDlNs9FLM+xGpanQvrGhP";
    const KEY_B: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIHlFEH4rpgS8CRxkHrDBR2k6DNPUeOoYKVen78ZfW+wV";
    const FP_A: &str = "SHA256:nvlFdgdINr1kn+k9bBVxJuX0kkyitXlgrAj2KauL7jw";
    const FP_B: &str = "SHA256:T4ohE3Z3gI6QIzaZB3SZ/2JfO4ItJdzLUtEX+oLH3ek";

    fn identity(key: &str, comment: &str) -> AgentIdentity {
        AgentIdentity::PublicKey { key: PublicKey::from_openssh(key).unwrap(), comment: comment.into() }
    }

    fn fingerprints(keys: &[PublicKey]) -> Vec<String> {
        keys.iter().map(|k| k.fingerprint(HashAlg::Sha256).to_string()).collect()
    }

    #[test]
    fn without_a_filter_every_agent_key_is_offered_in_order() {
        let all = vec![identity(KEY_A, "work-laptop"), identity(KEY_B, "personal")];
        assert_eq!(fingerprints(&pick_identities(all, None).unwrap()), [FP_A, FP_B]);
    }

    #[test]
    fn a_filter_offers_only_the_matching_identity_by_fingerprint_or_comment() {
        let all = || vec![identity(KEY_A, "work-laptop"), identity(KEY_B, "personal")];
        assert_eq!(fingerprints(&pick_identities(all(), Some(FP_B)).unwrap()), [FP_B]);
        assert_eq!(fingerprints(&pick_identities(all(), Some("work-laptop")).unwrap()), [FP_A]);
        assert_eq!(fingerprints(&pick_identities(all(), Some("  personal ")).unwrap()), [FP_B]);
        // Un filtro en blanco equivale a no filtrar.
        assert_eq!(pick_identities(all(), Some("   ")).unwrap().len(), 2);
    }

    #[test]
    fn a_filter_that_matches_nothing_never_falls_back_to_other_keys() {
        let all = vec![identity(KEY_A, "work-laptop")];
        let err = pick_identities(all, Some(FP_B)).unwrap_err();
        assert!(err.contains("ninguna identidad"), "{err}");
    }

    #[test]
    fn an_empty_agent_is_reported_and_the_offer_is_capped() {
        assert!(pick_identities(vec![], None).unwrap_err().contains("no tiene claves"));
        let many: Vec<_> = (0..12).map(|i| identity(KEY_A, &format!("k{i}"))).collect();
        assert_eq!(pick_identities(many, None).unwrap().len(), MAX_AGENT_IDENTITIES);
    }

    #[test]
    fn agent_errors_never_contain_key_material() {
        for err in [
            pick_identities(vec![], None).unwrap_err(),
            pick_identities(vec![identity(KEY_A, "x")], Some("y")).unwrap_err(),
        ] {
            assert!(!err.contains("AAAAC3"), "{err}");
        }
    }

    #[test]
    fn host_and_user_are_required() {
        let mut ssh = SshSettings::default();
        assert!(validate(&ssh).unwrap_err().contains("host"));
        ssh.host = "h".into();
        assert!(validate(&ssh).unwrap_err().contains("usuario"));
        ssh.user = "u".into();
        assert!(validate(&ssh).is_ok());
    }

    /// Agente en memoria (no toca el del usuario) con las claves privadas indicadas.
    async fn memory_agent(key_paths: &[String]) -> DynAgent {
        let (client_side, server_side) = tokio::io::duplex(64 * 1024);
        let connections = futures_util::stream::iter(vec![Ok::<_, std::io::Error>(server_side)]);
        tokio::spawn(russh::keys::agent::server::serve(connections, ()));
        let mut agent = AgentClient::connect(client_side).dynamic();
        for path in key_paths {
            let key = keys::load_secret_key(path, None).expect("clave de prueba");
            agent.add_identity(&key, &[]).await.expect("el agente acepta la clave");
        }
        agent
    }

    /// Necesita solo un sshd desechable: `HYRAX_SSH_TEST_{PORT,USER,KEY,WRONG_KEY,FP}` (sin frase). El destino del
    /// reenvío es el propio sshd, así que no hace falta ninguna base de datos.
    #[tokio::test]
    #[ignore = "necesita un sshd desechable"]
    async fn agent_authentication_offers_only_the_allowed_identities() {
        let var = |n: &str| std::env::var(n).unwrap_or_else(|_| panic!("falta {n}"));
        let port: u16 = var("HYRAX_SSH_TEST_PORT").parse().unwrap();
        let (good, wrong) = (var("HYRAX_SSH_TEST_KEY"), var("HYRAX_SSH_TEST_WRONG_KEY"));
        let good_fp = keys::load_secret_key(&good, None).unwrap().public_key().fingerprint(HashAlg::Sha256).to_string();
        let ssh = |identity: Option<String>| SshSettings {
            enabled: true,
            host: "127.0.0.1".into(),
            port,
            user: var("HYRAX_SSH_TEST_USER"),
            use_agent: true,
            agent_identity: identity,
            fingerprint: Some(var("HYRAX_SSH_TEST_FP")),
            ..Default::default()
        };
        let open = |settings: SshSettings, agent: DynAgent| async move {
            open_with(&settings, "127.0.0.1", port, Some(agent)).await.map(|t| t.local_port)
        };

        // 1. El agente tiene la clave autorizada (y otra que no): entra, sin ruta de clave ni frase.
        let agent = memory_agent(&[wrong.clone(), good.clone()]).await;
        assert!(open(ssh(None), agent).await.is_ok());

        // 2. El agente solo tiene una clave que el servidor no conoce: rechazo claro.
        let agent = memory_agent(&[wrong.clone()]).await;
        let err = open(ssh(None), agent).await.unwrap_err();
        assert!(err.contains("rechazó"), "{err}");

        // 3. Con filtro por huella solo se ofrece esa identidad.
        let agent = memory_agent(&[wrong.clone(), good.clone()]).await;
        assert!(open(ssh(Some(good_fp.clone())), agent).await.is_ok());

        // 4. Un filtro que no coincide con nada no cae a las demás claves.
        let agent = memory_agent(&[good.clone()]).await;
        let err = open(ssh(Some("SHA256:inexistente".into())), agent).await.unwrap_err();
        assert!(err.contains("ninguna identidad"), "{err}");

        // 5. Agente vacío.
        let agent = memory_agent(&[]).await;
        let err = open(ssh(None), agent).await.unwrap_err();
        assert!(err.contains("no tiene claves"), "{err}");

        // 6. La huella del servidor se sigue exigiendo con agente.
        let agent = memory_agent(&[good]).await;
        let mut changed = ssh(None);
        changed.fingerprint = Some("SHA256:otra".into());
        let err = open(changed, agent).await.unwrap_err();
        assert!(err.starts_with(CHANGED_KEY), "{err}");
    }

    /// Necesita un sshd y un Postgres desechables: `HYRAX_SSH_TEST_{PORT,USER,KEY,WRONG_KEY,FP}` y `HYRAX_WRITE_TEST_*`.
    /// Solo lee (`SELECT`) de la base `scratch`.
    #[tokio::test]
    #[ignore = "necesita un sshd y un Postgres desechables"]
    async fn tunnel_reaches_postgres_and_pins_the_host_key() {
        let var = |n: &str| std::env::var(n).unwrap_or_else(|_| panic!("falta {n}"));
        let ssh = SshSettings {
            enabled: true,
            host: "127.0.0.1".into(),
            port: var("HYRAX_SSH_TEST_PORT").parse().unwrap(),
            user: var("HYRAX_SSH_TEST_USER"),
            key_path: Some(var("HYRAX_SSH_TEST_KEY")),
            fingerprint: None,
            ..Default::default()
        };
        let mut profile = crate::testing::profile(true);
        let pg_port = profile.port;

        // 1. Sin huella guardada: se niega y devuelve la huella para confirmarla.
        profile.ssh = ssh.clone();
        let err = crate::db::connect(&profile).await.err().expect("debía fallar");
        assert_eq!(err, format!("{UNKNOWN_KEY}:{}", var("HYRAX_SSH_TEST_FP")));

        // 2. Con otra huella: es un cambio de clave, no una clave desconocida.
        profile.ssh.fingerprint = Some("SHA256:otra".into());
        let err = crate::db::connect(&profile).await.err().expect("debía fallar");
        assert!(err.starts_with(CHANGED_KEY), "{err}");

        // 3. Con la huella correcta pero una clave de usuario no autorizada: rechazo.
        profile.ssh.fingerprint = Some(var("HYRAX_SSH_TEST_FP"));
        profile.ssh.key_path = Some(var("HYRAX_SSH_TEST_WRONG_KEY"));
        let err = crate::db::connect(&profile).await.err().expect("debía fallar");
        assert!(err.contains("rechazó"), "{err}");

        // 4. Todo correcto: la sesión de Postgres viaja por el túnel.
        profile.ssh.key_path = Some(var("HYRAX_SSH_TEST_KEY"));
        let session = crate::db::connect(&profile).await.expect("debía conectar");
        let tunnel = session.tunnel.as_ref().expect("la sesión debe llevar el túnel");
        assert_ne!(tunnel.local_port, pg_port);
        assert_eq!(
            crate::testing::value(&session, "SELECT current_setting('port')").await.as_deref(),
            Some(pg_port.to_string().as_str())
        );
        assert!(crate::db::is_read_only(&session.client).await.unwrap());

        // 5. Si el servidor SSH no alcanza el destino, el error lo dice con claridad desde el principio.
        let mut unreachable = profile.clone();
        unreachable.port = 1;
        let err = crate::db::connect(&unreachable).await.err().expect("debía fallar");
        assert!(err.contains("reenvío hacia 127.0.0.1:1") || err.contains("reenviar hacia 127.0.0.1:1"), "{err}");

        // 6. Al soltar la sesión se cierra el puerto local.
        let local = tunnel.local_port;
        drop(session);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(tokio::net::TcpStream::connect(("127.0.0.1", local)).await.is_err());
    }
}

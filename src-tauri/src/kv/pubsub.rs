//! Pub/Sub: suscribirse a canales o patrones y ver los mensajes, y publicar.
//!
//! Una suscripción deja su conexión esperando mensajes, por eso va en una **conexión aparte** (nunca la de las
//! consultas) y con límites: como mucho `MAX_SUBSCRIPTIONS` a la vez, `MAX_SECONDS` de duración, `MAX_MESSAGES`
//! mensajes en total y `MAX_BYTES` de contenido. Los mensajes se guardan en un buffer circular y la interfaz los pide por
//! sondeo (`poll`): así no hace falta ningún canal de eventos y todo se puede probar. Publicar es una escritura: exige
//! la escritura habilitada.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::StreamExt;
use serde::Serialize;
use tokio::task::AbortHandle;

use super::KvSession;

pub const MAX_SUBSCRIPTIONS: usize = 5;
pub const MAX_SECONDS: u64 = 30 * 60;
pub const MAX_MESSAGES: u64 = 5000;
pub const MAX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_NAMES: usize = 20;
const MAX_NAME_LEN: usize = 512;
/// Cuántos mensajes recientes se conservan para la interfaz.
const BUFFER: usize = 1000;
/// Cuánto de cada mensaje se muestra (el resto se indica como cortado).
const MAX_SHOWN: usize = 16 * 1024;
const MAX_PUBLISH_BYTES: usize = 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub seq: u64,
    /// Milisegundos desde 1970.
    pub at_ms: u64,
    pub channel: String,
    /// El patrón con el que llegó, si la suscripción era por patrón.
    pub pattern: Option<String>,
    pub payload: String,
    pub bytes: usize,
    pub truncated: bool,
    /// El contenido no es texto UTF-8 (se muestra con sustituciones).
    pub binary: bool,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Polled {
    pub messages: Vec<Message>,
    /// Número del último mensaje visto: la siguiente petición pide los posteriores.
    pub last_seq: u64,
    /// Mensajes que se perdieron porque el buffer se llenó antes de que la interfaz los pidiera.
    pub dropped: u64,
    /// Por qué terminó la suscripción (`None` mientras sigue activa).
    pub ended: Option<String>,
    pub total: u64,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Subscribed {
    pub id: u64,
    pub seconds: u64,
}

/// El buffer circular de una suscripción (aparte para probarlo sin red).
#[derive(Default)]
pub struct Buffer {
    items: VecDeque<Message>,
    next_seq: u64,
    total: u64,
    bytes: u64,
}

impl Buffer {
    /// Guarda un mensaje y dice si se llegó a algún tope (mensajes o bytes).
    pub fn push(&mut self, channel: &str, pattern: Option<String>, payload: &[u8], at_ms: u64) -> Option<&'static str> {
        self.next_seq += 1;
        self.total += 1;
        self.bytes += payload.len() as u64;
        let shown = &payload[..payload.len().min(MAX_SHOWN)];
        let (text, binary) = match std::str::from_utf8(shown) {
            Ok(t) => (t.to_string(), false),
            // Un corte en mitad de un carácter no vuelve binario un texto que sí lo es.
            Err(e) if payload.len() > MAX_SHOWN && e.error_len().is_none() => (String::from_utf8_lossy(&shown[..e.valid_up_to()]).into_owned(), false),
            Err(_) => (String::from_utf8_lossy(shown).into_owned(), true),
        };
        if self.items.len() == BUFFER {
            self.items.pop_front();
        }
        self.items.push_back(Message {
            seq: self.next_seq,
            at_ms,
            channel: channel.to_string(),
            pattern,
            payload: text,
            bytes: payload.len(),
            truncated: payload.len() > MAX_SHOWN,
            binary,
        });
        if self.total >= MAX_MESSAGES {
            Some("se llegó al tope de mensajes")
        } else if self.bytes >= MAX_BYTES {
            Some("se llegó al tope de contenido")
        } else {
            None
        }
    }

    pub fn since(&self, after: u64) -> (Vec<Message>, u64, u64) {
        let first = self.items.front().map_or(self.next_seq + 1, |m| m.seq);
        let dropped = first.saturating_sub(after + 1);
        let messages: Vec<Message> = self.items.iter().filter(|m| m.seq > after).cloned().collect();
        (messages, self.next_seq, dropped)
    }
}

struct Sub {
    buffer: Mutex<Buffer>,
    ended: Mutex<Option<String>>,
    abort: Mutex<Option<AbortHandle>>,
}

impl Sub {
    fn end(&self, reason: &str) {
        let mut ended = self.ended.lock().unwrap();
        if ended.is_none() {
            *ended = Some(reason.to_string());
        }
    }
}

/// Las suscripciones de una sesión. Al soltarla (desconectar) se detienen todas.
#[derive(Default)]
pub struct Registry {
    next: AtomicU64,
    subs: Mutex<HashMap<u64, Arc<Sub>>>,
}

impl Drop for Registry {
    fn drop(&mut self) {
        for sub in self.subs.lock().unwrap().values() {
            if let Some(handle) = sub.abort.lock().unwrap().take() {
                handle.abort();
            }
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Valida y limpia los nombres de canales o patrones.
pub fn check_names(kind: &str, names: &[String]) -> Result<Vec<String>, String> {
    let mut clean: Vec<String> = Vec::new();
    for name in names.iter().map(|n| n.trim()).filter(|n| !n.is_empty()) {
        if name.len() > MAX_NAME_LEN {
            return Err(format!("El nombre del {kind} es demasiado largo (máximo {MAX_NAME_LEN} caracteres)."));
        }
        if !clean.iter().any(|c| c == name) {
            clean.push(name.to_string());
        }
    }
    if clean.len() > MAX_NAMES {
        return Err(format!("Demasiados {kind}s (máximo {MAX_NAMES})."));
    }
    Ok(clean)
}

pub async fn subscribe(session: &KvSession, channels: &[String], patterns: &[String], seconds: u64) -> Result<Subscribed, String> {
    let channels = check_names("canal", channels)?;
    let patterns = check_names("patrón", patterns)?;
    if channels.is_empty() && patterns.is_empty() {
        return Err("Indica al menos un canal o un patrón.".to_string());
    }
    let seconds = seconds.clamp(10, MAX_SECONDS);
    let registry = &session.pubsub;
    // Se limpian las que ya terminaron antes de contar.
    {
        let mut subs = registry.subs.lock().unwrap();
        subs.retain(|_, s| s.ended.lock().unwrap().is_none());
        if subs.len() >= MAX_SUBSCRIPTIONS {
            return Err(format!("Ya hay {MAX_SUBSCRIPTIONS} suscripciones activas: detén alguna."));
        }
    }
    let client = session.client(session.default_db)?;
    let mut pubsub = tokio::time::timeout(CONNECT_TIMEOUT, client.get_async_pubsub())
        .await
        .map_err(|_| "Redis tardó demasiado en responder.".to_string())?
        .map_err(|e| super::describe(&e))?;
    // Los errores de permisos (ACL) salen aquí, antes de devolver la suscripción.
    for channel in &channels {
        pubsub.subscribe(channel.as_str()).await.map_err(|e| super::describe(&e))?;
    }
    for pattern in &patterns {
        pubsub.psubscribe(pattern.as_str()).await.map_err(|e| super::describe(&e))?;
    }

    let id = registry.next.fetch_add(1, Ordering::Relaxed) + 1;
    let sub = Arc::new(Sub { buffer: Mutex::new(Buffer::default()), ended: Mutex::new(None), abort: Mutex::new(None) });
    registry.subs.lock().unwrap().insert(id, sub.clone());
    let task_sub = sub.clone();
    let handle = tokio::spawn(async move {
        let mut stream = pubsub.on_message();
        let deadline = tokio::time::sleep(Duration::from_secs(seconds));
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                msg = stream.next() => match msg {
                    Some(msg) => {
                        let pattern = msg.from_pattern().then(|| msg.get_pattern::<String>().ok()).flatten();
                        let limit = task_sub.buffer.lock().unwrap().push(msg.get_channel_name(), pattern, msg.get_payload_bytes(), now_ms());
                        if let Some(reason) = limit {
                            task_sub.end(reason);
                            break;
                        }
                    }
                    None => {
                        task_sub.end("Redis cerró la conexión");
                        break;
                    }
                },
                _ = &mut deadline => {
                    task_sub.end("se acabó el tiempo de la suscripción");
                    break;
                }
            }
        }
    });
    *sub.abort.lock().unwrap() = Some(handle.abort_handle());
    Ok(Subscribed { id, seconds })
}

fn find(session: &KvSession, id: u64) -> Result<Arc<Sub>, String> {
    session.pubsub.subs.lock().unwrap().get(&id).cloned().ok_or_else(|| "La suscripción ya no existe.".to_string())
}

/// Los mensajes posteriores a `after` (0 = desde el principio) y el estado de la suscripción.
pub fn poll(session: &KvSession, id: u64, after: u64) -> Result<Polled, String> {
    let sub = find(session, id)?;
    let (messages, last_seq, dropped) = sub.buffer.lock().unwrap().since(after);
    let total = sub.buffer.lock().unwrap().total;
    let ended = sub.ended.lock().unwrap().clone();
    Ok(Polled { messages, last_seq, dropped, ended, total })
}

/// Detiene la suscripción (y cierra su conexión).
pub fn unsubscribe(session: &KvSession, id: u64) -> Result<(), String> {
    let sub = find(session, id)?;
    if let Some(handle) = sub.abort.lock().unwrap().take() {
        handle.abort();
    }
    sub.end("detenida");
    session.pubsub.subs.lock().unwrap().remove(&id);
    Ok(())
}

/// Publica un mensaje (escritura: otros clientes lo reciben). Devuelve cuántos suscriptores lo recibieron.
pub async fn publish(session: &KvSession, db: i64, channel: &str, message: &str) -> Result<u64, String> {
    session.require_writable()?;
    let channel = channel.trim();
    if channel.is_empty() || channel.len() > MAX_NAME_LEN {
        return Err("El nombre del canal no es válido.".to_string());
    }
    if message.len() > MAX_PUBLISH_BYTES {
        return Err(format!("El mensaje es demasiado grande (máximo {} KB).", MAX_PUBLISH_BYTES / 1024));
    }
    session.run(db, redis::cmd("PUBLISH").arg(channel).arg(message)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_trimmed_deduplicated_and_bounded() {
        let names = vec![" a ".to_string(), "b".to_string(), "a".to_string(), "  ".to_string()];
        assert_eq!(check_names("canal", &names).unwrap(), vec!["a", "b"]);
        assert!(check_names("canal", &["x".repeat(MAX_NAME_LEN + 1)]).unwrap_err().contains("largo"));
        let many: Vec<String> = (0..=MAX_NAMES).map(|i| i.to_string()).collect();
        assert!(check_names("canal", &many).unwrap_err().contains("Demasiados"));
        assert!(check_names("canal", &[]).unwrap().is_empty());
    }

    #[test]
    fn the_buffer_keeps_the_latest_messages_and_reports_what_was_lost() {
        let mut b = Buffer::default();
        for i in 0..(BUFFER as u64 + 10) {
            b.push("c", None, format!("m{i}").as_bytes(), i);
        }
        let (all, last, dropped) = b.since(0);
        assert_eq!((all.len(), last, dropped), (BUFFER, BUFFER as u64 + 10, 10));
        assert_eq!(all[0].payload, "m10");
        // Pedir a partir del último visto no repite nada ni pierde nada.
        let (rest, last2, dropped2) = b.since(last);
        assert!(rest.is_empty());
        assert_eq!((last2, dropped2), (last, 0));
        b.push("c", Some("p*".into()), b"nuevo", 99);
        let (new, _, d) = b.since(last);
        assert_eq!((new.len(), d), (1, 0));
        assert_eq!((new[0].payload.as_str(), new[0].pattern.as_deref(), new[0].seq), ("nuevo", Some("p*"), last + 1));
    }

    #[test]
    fn long_and_binary_payloads_are_marked_and_the_limits_end_the_subscription() {
        let mut b = Buffer::default();
        b.push("c", None, &vec![b'x'; MAX_SHOWN + 5], 1);
        b.push("c", None, &[0xFF, 0xFE, 0x00], 2);
        // Cortar en mitad de «ñ» no vuelve binario el texto.
        let mut text = "a".repeat(MAX_SHOWN - 1).into_bytes();
        text.extend("ñ".as_bytes());
        b.push("c", None, &text, 3);
        let (all, _, _) = b.since(0);
        assert!(all[0].truncated && !all[0].binary && all[0].payload.len() == MAX_SHOWN && all[0].bytes == MAX_SHOWN + 5);
        assert!(all[1].binary && !all[1].truncated);
        assert!(all[2].truncated && !all[2].binary && all[2].payload.len() == MAX_SHOWN - 1);
        // Tope de mensajes.
        let mut b = Buffer::default();
        let mut reason = None;
        for _ in 0..MAX_MESSAGES {
            reason = b.push("c", None, b"x", 0);
        }
        assert!(reason.unwrap().contains("mensajes"));
        // Tope de contenido.
        let mut b = Buffer::default();
        let chunk = vec![b'a'; 1024 * 1024];
        let mut last = None;
        for _ in 0..8 {
            last = b.push("c", None, &chunk, 0);
        }
        assert!(last.unwrap().contains("contenido"));
    }
}

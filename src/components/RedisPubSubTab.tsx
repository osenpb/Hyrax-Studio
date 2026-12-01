import { useEffect, useRef, useState } from "react";
import { api, errorText, type KvPubSubMessage } from "../api";
import { copyText } from "../clipboard";
import { translateBackend } from "../i18n/backend";
import Icon from "./Icon";
import ModeChip from "./ModeChip";
import { t } from "../i18n";

interface Props {
  profileId: string;
  db: number;
  production: boolean;
  serverLabel: string;
  readOnly: boolean;
  onSetReadOnly: (readOnly: boolean, confirm?: string) => Promise<void>;
}

const POLL_MS = 700;
/** Cuántos mensajes se conservan en pantalla (el servidor guarda 1000). */
const MAX_SHOWN = 500;
const DURATIONS = [300, 900, 1800];

/** Nombres separados por comas, espacios o saltos de línea. */
const names = (text: string) =>
  text
    .split(/[\s,]+/)
    .map((n) => n.trim())
    .filter(Boolean);

const clock = (ms: number) => new Date(ms).toLocaleTimeString();

/** Suscripción en vivo a canales y patrones de Redis, y publicación de mensajes. */
export default function RedisPubSubTab({ profileId, db, production, serverLabel, readOnly, onSetReadOnly }: Props) {
  const [channels, setChannels] = useState("");
  const [patterns, setPatterns] = useState("");
  const [seconds, setSeconds] = useState(DURATIONS[0]);
  const [subId, setSubId] = useState<number | null>(null);
  const [messages, setMessages] = useState<KvPubSubMessage[]>([]);
  const [total, setTotal] = useState(0);
  const [lost, setLost] = useState(0);
  const [ended, setEnded] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [target, setTarget] = useState("");
  const [body, setBody] = useState("");
  const [sent, setSent] = useState<string | null>(null);
  const after = useRef(0);
  const log = useRef<HTMLDivElement>(null);
  const active = subId !== null && ended === null;

  // Sondeo mientras la suscripción está activa.
  useEffect(() => {
    if (subId === null || ended !== null) return;
    let cancelled = false;
    const timer = setInterval(async () => {
      try {
        const polled = await api.kvPubsubPoll(profileId, subId, after.current);
        if (cancelled) return;
        after.current = polled.lastSeq;
        setTotal(polled.total);
        if (polled.dropped > 0) setLost((n) => n + polled.dropped);
        if (polled.messages.length > 0) setMessages((prev) => [...prev, ...polled.messages].slice(-MAX_SHOWN));
        if (polled.ended) setEnded(polled.ended);
      } catch (e) {
        if (!cancelled) {
          setError(errorText(e));
          setEnded(t("se perdió la suscripción"));
        }
      }
    }, POLL_MS);
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
  }, [profileId, subId, ended]);

  useEffect(() => {
    if (log.current) log.current.scrollTop = log.current.scrollHeight;
  }, [messages]);

  // Al cerrar la pestaña se corta la suscripción (y con ella su conexión).
  const current = useRef<number | null>(null);
  current.current = subId;
  useEffect(
    () => () => {
      if (current.current !== null) void api.kvUnsubscribe(profileId, current.current).catch(() => undefined);
    },
    [profileId],
  );

  const start = async () => {
    const chans = names(channels);
    const pats = names(patterns);
    if (chans.length === 0 && pats.length === 0) {
      setError(t("Indica al menos un canal o un patrón."));
      return;
    }
    setBusy(true);
    setError(null);
    try {
      if (subId !== null) await api.kvUnsubscribe(profileId, subId).catch(() => undefined);
      const sub = await api.kvSubscribe(profileId, chans, pats, seconds);
      after.current = 0;
      setMessages([]);
      setTotal(0);
      setLost(0);
      setEnded(null);
      setSubId(sub.id);
      if (!target && chans.length > 0) setTarget(chans[0]);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const stop = async () => {
    if (subId === null) return;
    setBusy(true);
    try {
      await api.kvUnsubscribe(profileId, subId);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setEnded(t("detenida"));
      setSubId(null);
      setBusy(false);
    }
  };

  const publish = async () => {
    setError(null);
    setSent(null);
    try {
      const receivers = await api.kvPublish(profileId, db, target.trim(), body);
      setSent(t("Publicado: {n} suscriptores lo recibieron.", { n: receivers }));
    } catch (e) {
      setError(errorText(e));
    }
  };

  return (
    <div className={"tab-body" + (production ? " is-prod" : "")}>
      <div className="toolbar wrap">
        <span className="chip chip-plain">
          <Icon name="server" size={13} /> {serverLabel}
        </span>
        <ModeChip readOnly={readOnly} production={production} database={serverLabel} target="server" onSet={onSetReadOnly} onError={setError} />
        <span className="spacer" />
        <button onClick={() => setMessages([])} disabled={messages.length === 0}>
          {t("Limpiar")}
        </button>
      </div>
      <form
        className="kv-pubsub-form"
        onSubmit={(e) => {
          e.preventDefault();
          if (!active && !busy) void start();
        }}
      >
        <label>
          {t("Canales")}
          <input aria-label={t("Canales")} value={channels} placeholder="notificaciones, pedidos" spellCheck={false} disabled={active} onChange={(e) => setChannels(e.target.value)} />
        </label>
        <label>
          {t("Patrones")}
          <input aria-label={t("Patrones")} value={patterns} placeholder="eventos:*" spellCheck={false} disabled={active} onChange={(e) => setPatterns(e.target.value)} />
        </label>
        <label>
          {t("Duración máxima")}
          <select aria-label={t("Duración máxima")} value={seconds} disabled={active} onChange={(e) => setSeconds(Number(e.target.value))}>
            {DURATIONS.map((s) => (
              <option key={s} value={s}>
                {t("{n} min", { n: s / 60 })}
              </option>
            ))}
          </select>
        </label>
        {active ? (
          <button type="button" className="danger" onClick={() => void stop()} disabled={busy}>
            <Icon name="stop" size={12} /> {t("Detener")}
          </button>
        ) : (
          <button type="submit" className="primary" disabled={busy}>
            <Icon name="play" size={12} /> {t("Escuchar")}
          </button>
        )}
      </form>
      <p className="muted kv-pubsub-status" role="status">
        {active
          ? t("Escuchando… {n} mensajes", { n: total })
          : ended
            ? t("Suscripción terminada: {reason}. {n} mensajes.", { reason: translateBackend(ended), n: total })
            : t("Indica canales (nombres exactos) o patrones (con * ? [ ]) y pulsa Escuchar. La suscripción usa su propia conexión y se detiene sola.")}
        {lost > 0 ? " " + t("{n} mensajes se perdieron por llegar demasiado rápido.", { n: lost }) : ""}
      </p>
      {error && (
        <div className="alert alert-error">
          <Icon name="alert" size={15} />
          <span>{error}</span>
        </div>
      )}
      <div className="kv-console-log" ref={log} aria-label={t("Mensajes recibidos")}>
        {messages.length === 0 && <div className="muted kv-console-hint">{t("Aquí aparecerán los mensajes.")}</div>}
        {messages.map((m) => (
          <div key={m.seq} className="kv-console-entry">
            <div className="kv-console-line">
              <span className="muted">{clock(m.atMs)}</span> <code>{m.channel}</code>
              {m.pattern && <span className="muted"> ({t("patrón")} {m.pattern})</span>}
              <button className="ghost icon-btn" title={t("Copiar el mensaje")} aria-label={t("Copiar el mensaje")} onClick={() => void copyText(m.payload)}>
                <Icon name="copy" size={12} />
              </button>
              {m.truncated && <span className="muted"> · {t("cortado ({n} bytes)", { n: m.bytes })}</span>}
              {m.binary && <span className="muted"> · {t("no es texto")}</span>}
            </div>
            <pre className="kv-console-out">{m.payload}</pre>
          </div>
        ))}
      </div>
      <form
        className="kv-console-input kv-pubsub-publish"
        onSubmit={(e) => {
          e.preventDefault();
          if (!readOnly && target.trim()) void publish();
        }}
      >
        <input aria-label={t("Canal donde publicar")} value={target} placeholder={t("canal")} spellCheck={false} onChange={(e) => setTarget(e.target.value)} />
        <input aria-label={t("Mensaje a publicar")} value={body} placeholder={t("mensaje")} spellCheck={false} onChange={(e) => setBody(e.target.value)} />
        <button type="submit" disabled={readOnly || !target.trim()} title={readOnly ? t("Habilita la escritura para hacer cambios") : undefined}>
          {t("Publicar")}
        </button>
      </form>
      {sent && (
        <p className="muted kv-pubsub-status" role="status">
          {sent}
        </p>
      )}
    </div>
  );
}

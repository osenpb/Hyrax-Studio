import { useEffect, useRef, useState } from "react";
import { api, errorText, type KvCommandHelp } from "../api";
import { copyText } from "../clipboard";
import Icon from "./Icon";
import ModeChip from "./ModeChip";
import SuggestInput from "./SuggestInput";
import { suggestRedis } from "../redisSuggest";
import { t } from "../i18n";

interface Props {
  profileId: string;
  /** Base numerada con la que empieza la consola. */
  db: number;
  production: boolean;
  serverLabel: string;
  readOnly: boolean;
  onSetReadOnly: (readOnly: boolean, confirm?: string) => Promise<void>;
  onDatabase?: (db: number) => void;
}

interface Entry {
  id: number;
  db: number;
  line: string;
  text: string;
  isError: boolean;
  ms: number | null;
}

const MAX_ENTRIES = 200;
const MAX_HISTORY = 100;

/** Consola de comandos de Redis: lectura siempre; escritura solo con la escritura habilitada; lo peligroso, nunca. */
export default function RedisConsoleTab({ profileId, db: initialDb, production, serverLabel, readOnly, onSetReadOnly, onDatabase }: Props) {
  const [db, setDb] = useState(initialDb);
  const [line, setLine] = useState("");
  const [entries, setEntries] = useState<Entry[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const history = useRef<string[]>([]);
  const cursor = useRef<number>(-1);
  const counter = useRef(0);
  const log = useRef<HTMLDivElement>(null);
  /** Una muestra de las claves de la base (leída con SCAN, nunca KEYS) para completar nombres. */
  const [knownKeys, setKnownKeys] = useState<string[]>([]);
  const helpCache = useRef<Map<string, KvCommandHelp | null>>(new Map());
  const [help, setHelp] = useState<KvCommandHelp | null>(null);

  useEffect(() => {
    let cancelled = false;
    setKnownKeys([]);
    api
      .kvScan(profileId, db, "0", "", 1000, null)
      .then((page) => {
        if (!cancelled) setKnownKeys(page.keys.filter((k) => !k.lossy).map((k) => k.key));
      })
      .catch(() => undefined); // sin sugerencias de claves; la consola sigue funcionando
    return () => {
      cancelled = true;
    };
  }, [profileId, db]);

  // Ayuda en línea: en cuanto hay una orden seguida de un espacio se pide su sintaxis (una vez por orden y servidor).
  const commandName = /^\s*([A-Za-z][A-Za-z0-9_.|-]*)\s/.exec(line)?.[1]?.toLowerCase() ?? null;
  useEffect(() => {
    if (!commandName) {
      setHelp(null);
      return;
    }
    const cached = helpCache.current.get(commandName);
    if (cached !== undefined) {
      setHelp(cached);
      return;
    }
    let cancelled = false;
    api
      .kvCommandHelp(profileId, db, commandName)
      .then((found) => helpCache.current.set(commandName, found))
      .catch(() => helpCache.current.set(commandName, null))
      .finally(() => {
        if (!cancelled) setHelp(helpCache.current.get(commandName) ?? null);
      });
    return () => {
      cancelled = true;
    };
  }, [commandName, profileId, db]);

  useEffect(() => {
    if (log.current) log.current.scrollTop = log.current.scrollHeight;
  }, [entries]);

  const add = (entry: Omit<Entry, "id">) =>
    setEntries((prev) => [...prev, { ...entry, id: ++counter.current }].slice(-MAX_ENTRIES));

  const run = async () => {
    const text = line.trim();
    if (!text || busy) return;
    setBusy(true);
    setError(null);
    history.current = [text, ...history.current.filter((h) => h !== text)].slice(0, MAX_HISTORY);
    cursor.current = -1;
    setLine("");
    try {
      const out = await api.kvCommand(profileId, db, text);
      add({ db, line: text, text: out.text, isError: out.isError, ms: out.elapsedMs });
    } catch (e) {
      // Rechazos previos (orden bloqueada, solo lectura, comillas…): se muestran en el registro como la respuesta.
      add({ db, line: text, text: errorText(e), isError: true, ms: null });
    } finally {
      setBusy(false);
    }
  };

  const recall = (step: 1 | -1) => {
    const list = history.current;
    if (list.length === 0) return;
    const next = Math.min(list.length - 1, Math.max(-1, cursor.current + step));
    cursor.current = next;
    setLine(next === -1 ? "" : list[next]);
  };

  return (
    <div className={"tab-body" + (production ? " is-prod" : "")}>
      <div className="toolbar wrap">
        <label className="inline-select">
          {t("Base")}
          <input
            type="number"
            min={0}
            className="kv-db-input"
            aria-label={t("Base numerada de la consola")}
            value={db}
            onChange={(e) => {
              const next = Math.max(0, Math.floor(Number(e.target.value)) || 0);
              setDb(next);
              onDatabase?.(next);
            }}
          />
        </label>
        <ModeChip readOnly={readOnly} production={production} database={serverLabel} target="server" onSet={onSetReadOnly} onError={setError} />
        <span className="spacer" />
        <button onClick={() => setEntries([])} disabled={entries.length === 0}>
          {t("Limpiar")}
        </button>
      </div>
      {error && (
        <div className="alert alert-error">
          <Icon name="alert" size={15} />
          <span>{error}</span>
        </div>
      )}
      <div className="kv-console-log" ref={log} aria-label={t("Registro de la consola")}>
        {entries.length === 0 && (
          <div className="muted kv-console-hint">
            {t("Escribe una orden de Redis, por ejemplo GET clave o HGETALL usuario:1. Las de lectura salen siempre; las de escritura, solo con la escritura habilitada; FLUSHALL, CONFIG, EVAL, KEYS y similares nunca.")}
          </div>
        )}
        {entries.map((entry) => (
          <div key={entry.id} className="kv-console-entry">
            <div className="kv-console-line">
              <span className="muted">db{entry.db}&gt;</span> <code>{entry.line}</code>
              <button className="ghost icon-btn" title={t("Copiar la respuesta")} aria-label={t("Copiar la respuesta")} onClick={() => void copyText(entry.text)}>
                <Icon name="copy" size={12} />
              </button>
              {entry.ms !== null && <span className="muted kv-console-ms">{entry.ms} ms</span>}
            </div>
            <pre className={"kv-console-out" + (entry.isError ? " is-error" : "")}>{entry.text}</pre>
          </div>
        ))}
      </div>
      {help && (
        <div className="kv-console-help muted" aria-label={t("Ayuda de la orden")}>
          <code>{help.syntax}</code>
          {help.summary && <span> — {help.summary}</span>}
          {help.complexity && <span> · {t("Complejidad")}: {help.complexity}</span>}
        </div>
      )}
      <form
        className="kv-console-input"
        onSubmit={(e) => {
          e.preventDefault();
          void run();
        }}
      >
        <span className="muted">db{db}&gt;</span>
        <SuggestInput
          className="kv-console-field"
          autoFocus
          ariaLabel={t("Orden de Redis")}
          value={line}
          placeholder={t("Escribe una orden y pulsa Enter")}
          onChange={setLine}
          onSubmit={() => void run()}
          suggest={(text, caret, force) => suggestRedis(text, caret, force, knownKeys)}
          onHistory={(direction) => recall(direction === -1 ? 1 : -1)}
        />
        <button type="submit" className="primary" disabled={busy || !line.trim()}>
          <Icon name="play" size={12} /> {t("Ejecutar")}
        </button>
      </form>
    </div>
  );
}

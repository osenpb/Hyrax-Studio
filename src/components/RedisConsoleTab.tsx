import { useEffect, useRef, useState } from "react";
import { api, errorText } from "../api";
import { copyText } from "../clipboard";
import Icon from "./Icon";
import ModeChip from "./ModeChip";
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
      <form
        className="kv-console-input"
        onSubmit={(e) => {
          e.preventDefault();
          void run();
        }}
      >
        <span className="muted">db{db}&gt;</span>
        <input
          autoFocus
          aria-label={t("Orden de Redis")}
          autoComplete="off"
          spellCheck={false}
          value={line}
          placeholder={t("Escribe una orden y pulsa Enter")}
          onChange={(e) => setLine(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "ArrowUp") {
              e.preventDefault();
              recall(1);
            } else if (e.key === "ArrowDown") {
              e.preventDefault();
              recall(-1);
            }
          }}
        />
        <button type="submit" className="primary" disabled={busy || !line.trim()}>
          <Icon name="play" size={12} /> {t("Ejecutar")}
        </button>
      </form>
    </div>
  );
}

import { useEffect, useMemo, useRef, useState } from "react";
import { api, errorText, type MongoShellOutput } from "../api";
import { copyText } from "../clipboard";
import { formatShell } from "../ejson";
import { suggestShell } from "../mongoShellSuggest";
import Icon from "./Icon";
import JsonText from "./JsonText";
import SuggestInput from "./SuggestInput";
import { t } from "../i18n";

interface Props {
  profileId: string;
  /** Base con la que empieza el shell (`use` la cambia). */
  database: string;
  production: boolean;
  /** Texto con el que se llena la línea de entrada, sin ejecutarlo. */
  initialInput?: string;
  /** El título de la pestaña sigue a la base actual. */
  onDatabase?: (database: string) => void;
}

interface Entry {
  id: number;
  database: string;
  input: string;
  output?: MongoShellOutput;
  error?: string;
  /** Mensaje local del shell (help). */
  notice?: string;
}

const MAX_ENTRIES = 200;
const MAX_HISTORY = 100;
// Historial de lo escrito: vive solo mientras la aplicación está abierta (los filtros pueden llevar datos sensibles).
const history: string[] = [];

const HELP = `Comandos del shell (solo lectura, sin JavaScript):
  show dbs · show collections · use <base> · db
  db.coleccion.find(filtro, proyección).sort({ campo: -1 }).skip(n).limit(n)
  db.coleccion.findOne(filtro)
  db.coleccion.aggregate([ { $match: { … } }, { $group: { … } } ])
  db.coleccion.countDocuments(filtro) · estimatedDocumentCount() · distinct("campo", filtro)
  .explain() al final de find o aggregate muestra el plan (también "executionStats")
  db.getCollection("mi-coleccion") · db["mi-coleccion"] · db.getCollectionNames()
Valores: ObjectId("…"), ISODate("2026-03-01"), NumberLong("…"), NumberDecimal("…"), UUID("…"), /regex/i.
Tab o Ctrl+Espacio sugiere · flechas arriba y abajo recorren el historial · "clear" limpia la pantalla.`;

/** Plantillas para empezar: `{c}` es la colección (la primera de la base, o un nombre de ejemplo). */
const TEMPLATES: { label: string; text: string }[] = [
  { label: "Primeros 10 documentos", text: "{c}.find({}).limit(10)" },
  { label: "Filtrar, elegir campos y ordenar", text: '{c}.find({ campo: "valor" }, { campo: 1 }).sort({ campo: -1 })' },
  { label: "Contar documentos", text: "{c}.countDocuments({})" },
  { label: "Valores distintos de un campo", text: '{c}.distinct("campo")' },
  { label: "Agrupar y contar", text: '{c}.aggregate([{ $group: { _id: "$campo", total: { $sum: 1 } } }, { $sort: { total: -1 } }])' },
  { label: "Filtrar con $match y limitar", text: '{c}.aggregate([{ $match: { campo: "valor" } }, { $limit: 10 }])' },
  { label: "Explicar una consulta", text: '{c}.find({ campo: "valor" }).explain("executionStats")' },
];

function collectionRef(name: string | undefined): string {
  if (!name) return "db.coleccion";
  return /^[A-Za-z_][A-Za-z0-9_]*$/.test(name) ? `db.${name}` : `db.getCollection(${JSON.stringify(name)})`;
}

function parseValue(json: string): unknown {
  try {
    return JSON.parse(json);
  } catch {
    return json;
  }
}

export default function MongoShellTab({ profileId, database, production, initialInput, onDatabase }: Props) {
  const [db, setDb] = useState(database);
  const [input, setInput] = useState(initialInput ?? "");
  const [entries, setEntries] = useState<Entry[]>([]);
  const [running, setRunning] = useState(false);
  const [collections, setCollections] = useState<string[]>([]);
  const [databases, setDatabases] = useState<string[]>([]);
  const [copied, setCopied] = useState<number | null>(null);
  const counter = useRef(0);
  const cursor = useRef(history.length);
  const draft = useRef("");
  const scroller = useRef<HTMLDivElement>(null);

  // Nombres para el autocompletado: son una comodidad, si fallan simplemente no hay sugerencias.
  useEffect(() => {
    let cancelled = false;
    api
      .mongoListCollections(profileId, db)
      .then((list) => !cancelled && setCollections(list.map((c) => c.name)))
      .catch(() => !cancelled && setCollections([]));
    return () => {
      cancelled = true;
    };
  }, [profileId, db]);

  useEffect(() => {
    let cancelled = false;
    api
      .mongoListDatabases(profileId)
      .then((list) => !cancelled && setDatabases(list.map((d) => d.name)))
      .catch(() => !cancelled && setDatabases([]));
    return () => {
      cancelled = true;
    };
  }, [profileId]);

  useEffect(() => {
    const el = scroller.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [entries]);

  const ctx = useMemo(() => ({ collections, databases }), [collections, databases]);

  const push = (entry: Entry) => setEntries((prev) => [...prev, entry].slice(-MAX_ENTRIES));
  const patch = (id: number, change: Partial<Entry>) =>
    setEntries((prev) => prev.map((e) => (e.id === id ? { ...e, ...change } : e)));

  const submit = async () => {
    const text = input.trim();
    if (!text || running) return;
    if (history[history.length - 1] !== text) history.push(text);
    if (history.length > MAX_HISTORY) history.shift();
    cursor.current = history.length;
    draft.current = "";
    setInput("");

    const id = ++counter.current;
    if (/^(clear|cls)$/i.test(text)) {
      setEntries([]);
      return;
    }
    if (/^help$/i.test(text)) {
      push({ id, database: db, input: text, notice: t(HELP) });
      return;
    }
    push({ id, database: db, input: text });
    setRunning(true);
    try {
      const output = await api.mongoShell(profileId, db, text);
      if (output.kind === "use") {
        setDb(output.database);
        onDatabase?.(output.database);
      }
      patch(id, { output });
    } catch (e) {
      patch(id, { error: errorText(e) });
    } finally {
      setRunning(false);
    }
  };

  const recall = (direction: -1 | 1) => {
    if (history.length === 0) return;
    if (cursor.current === history.length) draft.current = input;
    const next = Math.min(history.length, Math.max(0, cursor.current + direction));
    cursor.current = next;
    setInput(next === history.length ? draft.current : history[next]);
  };

  const copy = async (id: number, text: string) => {
    await copyText(text);
    setCopied(id);
    setTimeout(() => setCopied((c) => (c === id ? null : c)), 1500);
  };

  const outputText = (o: MongoShellOutput): string => {
    switch (o.kind) {
      case "documents":
        return o.documents.map((d) => formatShell(parseValue(d))).join("\n");
      case "value":
        return formatShell(parseValue(o.json));
      case "text":
        return o.lines.join("\n");
      default:
        return "";
    }
  };

  return (
    <div className={"tab-body" + (production ? " is-prod" : "")}>
      <div className="toolbar wrap">
        <span className="chip chip-plain">
          <Icon name="database" size={13} /> {db}
        </span>
        <span
          className="chip chip-plain"
          title={t("Hyrax solo lee en esta versión. MongoDB no tiene solo lectura por sesión: la protección real es un usuario con el rol read.")}
        >
          <Icon name="lock" size={12} /> {t("Solo lectura")}
        </span>
        <span className="spacer" />
        <select
          aria-label={t("Plantillas")}
          value=""
          onChange={(e) => {
            const template = TEMPLATES[Number(e.target.value)];
            if (template) setInput(template.text.replace("{c}", collectionRef(collections[0])));
          }}
        >
          <option value="" disabled>
            {t("Plantillas…")}
          </option>
          {TEMPLATES.map((tpl, i) => (
            <option key={tpl.label} value={i}>
              {t(tpl.label)}
            </option>
          ))}
        </select>
        <button onClick={() => setEntries([])} disabled={entries.length === 0}>
          <Icon name="trash" size={13} /> {t("Limpiar")}
        </button>
      </div>

      <div className="shell-scroll" ref={scroller} aria-live="polite" aria-label={t("Resultados del shell")}>
        {entries.length === 0 && (
          <div className="shell-empty">
            <p>{t("Escribe un comando al estilo de mongosh. Por ejemplo:")}</p>
            <code>db.getCollectionNames()</code>
            <code>db.coleccion.find({"{}"}).limit(5)</code>
            <p className="muted">{t("«help» muestra lo que se puede usar. No se ejecuta JavaScript ni se escriben datos.")}</p>
          </div>
        )}
        {entries.map((e) => (
          <section key={e.id} className="shell-entry">
            <div className="shell-prompt">
              <span className="shell-ps">{e.database}&gt;</span>
              <span className="shell-cmd">{e.input}</span>
              {e.output && e.output.kind !== "use" && (
                <button className="ghost small" onClick={() => void copy(e.id, outputText(e.output!))}>
                  <Icon name="copy" size={12} /> {copied === e.id ? t("Copiado") : t("Copiar")}
                </button>
              )}
            </div>
            {!e.output && !e.error && !e.notice && <div className="muted shell-note">{t("Ejecutando…")}</div>}
            {e.notice && <pre className="shell-help">{e.notice}</pre>}
            {e.error && (
              <div className="alert alert-error">
                <Icon name="alert" size={15} />
                <span>{e.error}</span>
              </div>
            )}
            {e.output?.kind === "documents" && (
              <>
                {e.output.documents.length === 0 ? (
                  <div className="muted shell-note">{t("Sin resultados.")}</div>
                ) : (
                  e.output.documents.map((d, i) => <JsonText key={i} kind="shell" text={formatShell(parseValue(d))} />)
                )}
                <div className="muted shell-note">
                  {e.output.documents.length === 1 ? t("1 documento") : t("{n} documentos", { n: e.output.documents.length })}
                  {" · "}
                  {e.output.elapsedMs} ms
                  {e.output.hasMore &&
                    " · " + t("Hay más resultados: usa .skip(n) o .limit(n) (máximo 200), o añade $limit al pipeline.")}
                  {e.output.truncated && " · " + t("Se cortó por tamaño (documentos muy grandes). Usa una proyección.")}
                </div>
              </>
            )}
            {e.output?.kind === "value" && (
              <>
                <JsonText kind="shell" text={formatShell(parseValue(e.output.json))} />
                {e.output.truncated && <div className="muted shell-note">{t("Se muestran los primeros 1000 valores.")}</div>}
              </>
            )}
            {e.output?.kind === "text" && (
              <pre className="json-text">{e.output.lines.length ? e.output.lines.join("\n") : t("Sin resultados.")}</pre>
            )}
            {e.output?.kind === "use" && (
              <div className="muted shell-note">{t("Base de datos actual: {name}", { name: e.output.database })}</div>
            )}
          </section>
        ))}
      </div>

      <div className="shell-input">
        <span className="shell-ps">{db}&gt;</span>
        <SuggestInput
          className="shell-line"
          ariaLabel={t("Comando")}
          value={input}
          placeholder={t("db.coleccion.find({})  ·  help  ·  Tab sugiere")}
          onChange={setInput}
          onSubmit={() => void submit()}
          onHistory={recall}
          suggest={(text, caret, force) => suggestShell(text, caret, ctx, force)}
        />
        <button className="primary" onClick={() => void submit()} disabled={running || input.trim() === ""}>
          {running ? t("Ejecutando…") : t("Ejecutar")}
        </button>
      </div>
    </div>
  );
}

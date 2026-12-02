import { useEffect, useRef, useState } from "react";
import { format as formatSql } from "sql-formatter";
import {
  api,
  databaseOfSession,
  errorText,
  profileOfSession,
  type ExportFormat,
  type CompletionTable,
  type QueryOutput,
  type ResultSet,
} from "../api";
import { findDangers, type Danger } from "../sqlscan";
import { nameChain, tableAt } from "../sqlNames";
import { checksEnabled, problemRange, setChecksEnabled, worthChecking } from "../sqlChecks";
import { substituteParams, uniqueParams } from "../params";
import { parsePlan } from "../plan";
import { askExportPath } from "../exporting";
import {
  addHistory,
  clearHistory,
  historyEnabled,
  loadHistory,
  setHistoryEnabled,
  type HistoryItem,
} from "../history";
import LocalResult from "./LocalResult";
import ChartDialog from "./ChartDialog";
import { defaultColumns } from "../chart";
import ExportMenu from "./ExportMenu";
import ModeChip from "./ModeChip";
import ParamsDialog from "./ParamsDialog";
import PlanTree from "./PlanTree";
import SqlEditor, { type SqlEditorHandle } from "./SqlEditor";
import Icon from "./Icon";
import ScriptsDialog from "./ScriptsDialog";
import { t } from "../i18n";

interface Props {
  connId: string;
  connName: string;
  readOnly: boolean;
  production: boolean;
  /** El motor sabe mostrar el plan de ejecución; por omisión sí. */
  canExplain?: boolean;
  initialSql?: string;
  onTextChange?: (text: string) => void;
  onSetReadOnly: (readOnly: boolean, confirm?: string) => Promise<void>;
  onTitle: (title: string) => void;
  onPin: (label: string, result: ResultSet) => void;
  /** Abrir la tabla o vista cuyo nombre se señala en el editor. */
  onOpenTable?: (schema: string, table: string) => void;
  /** El motor admite confirmar o revertir a mano. */
  canTransact?: boolean;
  /** El motor puede avisar de errores sin ejecutar. */
  canCheck?: boolean;
}

const ROW_LIMIT = 5000;
const CHECK_DELAY_MS = 900;

const TIMEOUTS = [
  { ms: 15000, label: "15 s" },
  { ms: 60000, label: "1 min" },
  { ms: 300000, label: "5 min" },
  { ms: 0, label: "Sin límite" },
];

const stripTrailing = (text: string) => text.trim().replace(/;+\s*$/, "");

interface ParamAsk {
  names: string[];
  done: (values: Record<string, string | null> | null) => void;
}

export default function SqlTab({
  connId,
  connName,
  readOnly,
  production,
  canExplain = true,
  initialSql,
  onTextChange,
  onSetReadOnly,
  onTitle,
  onPin,
  onOpenTable,
  canTransact = false,
  canCheck = false,
}: Props) {
  const profileId = profileOfSession(connId);
  const editor = useRef<SqlEditorHandle>(null);
  const [output, setOutput] = useState<QueryOutput | null>(null);
  const [active, setActive] = useState(0);
  const [editorH, setEditorH] = useState(220);
  const [error, setError] = useState<string | null>(null);
  const [running, setRunning] = useState(false);
  const [elapsed, setElapsed] = useState(0);
  const [timeoutMs, setTimeoutMs] = useState(60000);
  const [danger, setDanger] = useState<{ text: string; dangers: Danger[] } | null>(null);
  const [dry, setDry] = useState(false);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [historyOn, setHistoryOn] = useState(historyEnabled);
  const [exporting, setExporting] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [file, setFile] = useState<{ path: string; name: string } | null>(null);
  const [paramAsk, setParamAsk] = useState<ParamAsk | null>(null);
  const [scriptsOpen, setScriptsOpen] = useState(false);
  const [charting, setCharting] = useState<ResultSet | null>(null);
  const [history, setHistory] = useState<HistoryItem[]>(() => loadHistory(profileId));
  const lastParams = useRef<Record<string, string | null>>({});
  const [tx, setTx] = useState<{ id: string; idleSeconds: number; statements: number; aborted: boolean } | null>(null);
  const [txBusy, setTxBusy] = useState(false);
  const openTx = useRef<string | null>(null);
  openTx.current = tx?.id ?? null;
  const [checksOn, setChecksOn] = useState(() => checksEnabled(production));
  const [problem, setProblem] = useState<string | null>(null);
  const [edited, setEdited] = useState(0);
  const tables = useRef<CompletionTable[]>([]);
  const runner = useRef<(all: boolean) => void>(() => undefined);
  const formatter = useRef<() => void>(() => undefined);
  const saver = useRef<() => void>(() => undefined);

  // Cerrar la pestaña no debe dejar una transacción abierta con sus bloqueos.
  useEffect(
    () => () => {
      if (openTx.current) void api.txFinish(openTx.current, false).catch(() => undefined);
    },
    [],
  );

  // Tras una pausa al escribir se repasa la sentencia del cursor. Con una transacción manual abierta no: lo que
  // ella creó no se ve desde la otra conexión.
  useEffect(() => {
    setProblem(null);
    editor.current?.setProblem(null);
    if (!canCheck || !checksOn || edited === 0 || running || tx) return;
    let cancelled = false;
    const timer = setTimeout(() => {
      const statement = editor.current?.cursorStatement();
      if (!statement || !worthChecking(statement.text, statement.before)) return;
      api
        .checkSql(connId, statement.text)
        .then((found) => {
          if (cancelled || !found) return;
          setProblem(found.message);
          const range = problemRange(statement.text, found.position);
          if (range) {
            editor.current?.setProblem({ from: statement.from + range.from, to: statement.from + range.to, message: found.message });
          }
        })
        .catch(() => undefined);
    }, CHECK_DELAY_MS);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [edited, checksOn, canCheck, connId, running, tx === null]);

  useEffect(() => {
    if (!running) return;
    const started = Date.now();
    setElapsed(0);
    const timer = setInterval(() => setElapsed(Date.now() - started), 100);
    return () => clearInterval(timer);
  }, [running]);

  useEffect(() => {
    let cancelled = false;
    api
      .completionSchema(connId)
      .then((found) => {
        if (cancelled) return;
        tables.current = found;
        const schema: Record<string, string[]> = {};
        for (const t of found) {
          schema[`${t.schema}.${t.table}`] = t.columns;
          if (t.schema === "public") schema[t.table] = t.columns;
        }
        editor.current?.setSchema(schema);
      })
      .catch(() => undefined);
    Promise.all([api.searchObjects(connId).catch(() => []), api.completionFks(connId).catch(() => [])]).then(
      ([objects, fks]) => {
        if (cancelled) return;
        editor.current?.setExtras({
          functions: objects.filter((o) => o.kind === "function" || o.kind === "procedure"),
          fks,
        });
      },
    );
    return () => {
      cancelled = true;
    };
  }, [connId]);

  const withParams = (text: string): Promise<string | null> => {
    const names = uniqueParams(text);
    if (names.length === 0) return Promise.resolve(text);
    return new Promise((resolve) => {
      setParamAsk({
        names,
        done: (values) => {
          setParamAsk(null);
          if (!values) return resolve(null);
          lastParams.current = { ...lastParams.current, ...values };
          try {
            resolve(substituteParams(text, values));
          } catch (e) {
            setError(errorText(e));
            resolve(null);
          }
        },
      });
    });
  };

  const execute = async (text: string, record: boolean, dryRun = false) => {
    if (!text.trim() || running) return;
    setRunning(true);
    setError(null);
    setNotice(null);
    setDry(dryRun);
    let ok = false;
    let ms: number | null = null;
    try {
      let out: QueryOutput | null;
      if (tx) {
        const done = await api.txRun(tx.id, text, ROW_LIMIT, timeoutMs);
        const ran = done.output !== null;
        setTx((open) => open && { ...open, statements: open.statements + (ran ? 1 : 0), aborted: done.aborted });
        if (done.error !== null) setError(done.error);
        out = done.output;
      } else {
        out = dryRun
          ? await api.runSqlDry(connId, text, ROW_LIMIT, timeoutMs)
          : await api.runSql(connId, text, ROW_LIMIT, timeoutMs);
      }
      setOutput(out);
      setActive(0);
      ok = out !== null;
      ms = out?.elapsedMs ?? null;
    } catch (e) {
      setOutput(null);
      setError(errorText(e));
    } finally {
      setRunning(false);
      if (record && historyOn) setHistory(addHistory(profileId, { sql: text.trim(), at: Date.now(), ms, ok }));
    }
  };

  const run = async (all: boolean) => {
    const raw = all ? (editor.current?.getRunnable() ?? "") : (editor.current?.getStatement() ?? "");
    if (!raw.trim() || running) return;
    const text = await withParams(raw);
    if (text === null) return;
    if (!readOnly) {
      // Dentro de una transacción el aviso sigue valiendo: confirmar la haría efectiva.
      const dangers = findDangers(text);
      if (dangers.length > 0) {
        setDanger({ text, dangers });
        return;
      }
    }
    return execute(text, true);
  };

  const dryRun = async () => {
    const raw = editor.current?.getRunnable() ?? "";
    const text = await withParams(raw);
    if (text !== null) await execute(text, false, true);
  };

  const explain = async (analyze: boolean) => {
    const raw = stripTrailing(editor.current?.getStatement() ?? "");
    if (!raw) return;
    const text = await withParams(raw);
    if (text === null) return;
    if (/^\s*explain\b/i.test(text)) return execute(text, false);
    return execute(`EXPLAIN (${analyze ? "ANALYZE, BUFFERS, " : ""}FORMAT JSON) ${text}`, false);
  };

  const exportResult = async (format: ExportFormat) => {
    const raw = editor.current?.getStatement() ?? "";
    if (!raw.trim()) return;
    setNotice(null);
    const text = await withParams(raw);
    if (text === null) return;
    const path = await askExportPath("consulta", format);
    if (!path) return;
    setExporting(true);
    setError(null);
    try {
      const result = await api.exportSql(connId, text, format, path);
      setNotice(t("Se exportaron {n} filas a {path}", { n: result.rows.toLocaleString(), path }));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setExporting(false);
    }
  };

  const goTo = (text: string, position: number) => {
    if (!onOpenTable) return;
    const found = tableAt(text, position, tables.current);
    if (found) {
      setNotice(null);
      onOpenTable(found.schema, found.table);
      return;
    }
    const chain = nameChain(text, position);
    if (chain) setNotice(t("No hay ninguna tabla o vista llamada {name}.", { name: chain.names.map((n) => n.value).join(".") }));
  };

  const formatCode = () => {
    try {
      editor.current?.transform((text) =>
        formatSql(text, { language: "postgresql", keywordCase: "upper", tabWidth: 2 }),
      );
      setError(null);
    } catch (e) {
      setError(t("No se pudo formatear: {error}", { error: errorText(e) }));
    }
  };

  const openFile = async () => {
    setError(null);
    try {
      const opened = await api.openTextFile("sql");
      if (!opened) return;
      editor.current?.setText(opened.content);
      setFile({ path: opened.path, name: opened.name });
      onTitle(opened.name);
      setNotice(t("Abierto {path}. Ctrl+Z recupera lo que había antes en el editor.", { path: opened.path }));
      editor.current?.focus();
    } catch (e) {
      setError(errorText(e));
    }
  };

  const saveFile = async (asNew: boolean) => {
    setError(null);
    try {
      const saved = await api.saveTextFile(
        editor.current?.getAll() ?? "",
        file?.name ?? t("consulta.sql"),
        asNew ? null : (file?.path ?? null),
      );
      if (!saved) return;
      setFile({ path: saved.path, name: saved.name });
      onTitle(saved.name);
      setNotice(t("Guardado en {path}", { path: saved.path }));
    } catch (e) {
      setError(errorText(e));
    }
  };

  runner.current = (all) => void run(all);
  formatter.current = formatCode;
  saver.current = () => void saveFile(false);

  const cancel = () => {
    // La transacción corre en su propia conexión.
    (tx && !exporting ? api.txCancel(tx.id) : api.cancelQuery(connId)).catch(() => undefined);
  };

  const beginTx = async () => {
    setTxBusy(true);
    setError(null);
    setNotice(null);
    try {
      const started = await api.txBegin(connId);
      setTx({ id: started.tx, idleSeconds: started.idleSeconds, statements: 0, aborted: false });
      setOutput(null);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setTxBusy(false);
    }
  };

  const finishTx = async (commit: boolean) => {
    if (!tx) return;
    setTxBusy(true);
    setError(null);
    try {
      await api.txFinish(tx.id, commit);
      setTx(null);
      setOutput(null);
      setNotice(commit ? t("Transacción confirmada: los cambios quedaron guardados.") : t("Transacción revertida: no se guardó ningún cambio."));
    } catch (e) {
      setError(errorText(e));
      // Si la sesión está en solo lectura la transacción sigue abierta; en los demás casos ya no existe.
      if (!readOnly) setTx(null);
    } finally {
      setTxBusy(false);
    }
  };

  const pick = (item: HistoryItem) => {
    editor.current?.setText(item.sql);
    setHistoryOpen(false);
    editor.current?.focus();
  };

  const current = output?.results[active];
  const soft = error !== null && /^(Consulta cancelada|Tiempo de espera|Query cancelled|Timeout)/.test(error);
  const isPlan = current?.columns.length === 1 && current.columns[0] === "QUERY PLAN";
  const planText = isPlan ? (current?.rows[0]?.[0] ?? "") : "";
  const plan = isPlan && current && current.rows.length === 1 ? parsePlan(planText) : null;
  const pinnable = current !== undefined && current.columns.length > 0 && !isPlan;

  const startSplit = (e: React.MouseEvent) => {
    e.preventDefault();
    const startY = e.clientY;
    const startH = editorH;
    const onMove = (ev: MouseEvent) => {
      const max = Math.max(120, window.innerHeight - 220);
      setEditorH(Math.min(max, Math.max(90, startH + ev.clientY - startY)));
    };
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
      document.body.style.cursor = "";
    };
    document.body.style.cursor = "row-resize";
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  return (
    <div
      className={"tab-body" + (production ? " is-prod" : "")}
      style={{ "--editor-h": `${editorH}px` } as React.CSSProperties}
    >
      <div className="toolbar wrap">
        {running ? (
          <button className="danger" onClick={cancel}>
            <Icon name="stop" size={12} /> {t("Cancelar")}
          </button>
        ) : (
          <>
            <button
              className="primary"
              onClick={() => void run(false)}
              title={t("Ejecuta la selección o, si no hay, la sentencia donde está el cursor (Ctrl+Enter)")}
            >
              <Icon name="play" size={12} /> {t("Ejecutar")}
            </button>
            <button onClick={() => void run(true)} title={t("Ejecuta la selección o todo el script (Ctrl+Mayús+Enter)")}>
              {t("Ejecutar todo")}
            </button>
          </>
        )}
        {canExplain && (
          <>
            <button onClick={() => void explain(false)} disabled={running} title={t("EXPLAIN: muestra el plan sin ejecutar la consulta")}>
              {t("Explicar")}
            </button>
            <button
              onClick={() => void explain(true)}
              disabled={running || !readOnly}
              title={
                readOnly
                  ? t("EXPLAIN ANALYZE: ejecuta la consulta y muestra tiempos reales")
                  : t("ANALYZE ejecuta la consulta de verdad: solo disponible en modo solo lectura")
              }
            >
              {t("Analizar")}
            </button>
          </>
        )}
        <button onClick={formatCode} title={t("Formatear SQL (Mayús+Alt+F). Si hay selección, solo formatea la selección.")}>
          {t("Formatear")}
        </button>
        <button onClick={() => void openFile()} title={t("Abrir un script .sql")}>
          <Icon name="folder" size={12} /> {t("Abrir…")}
        </button>
        <button onClick={() => setScriptsOpen(true)} title={t("Carpeta de scripts guardados y plantillas propias")}>
          <Icon name="code" size={12} /> {t("Scripts")}
        </button>
        <button
          onClick={() => void saveFile(false)}
          title={file ? t("Guardar en {path} (Ctrl+S)", { path: file.path }) : t("Guardar el script en un archivo .sql (Ctrl+S)")}
        >
          <Icon name="save" size={12} /> {t("Guardar")}
        </button>
        {file && (
          <button onClick={() => void saveFile(true)} title={t("Guardar una copia con otro nombre")}>
            {t("Guardar como…")}
          </button>
        )}
        <button
          className={historyOpen ? "toggled" : ""}
          onClick={() => setHistoryOpen((o) => !o)}
          title={t("Consultas ejecutadas anteriormente en este servidor")}
        >
          Historial{history.length > 0 ? ` (${history.length})` : ""}
        </button>
        {canCheck && (
          <label
            className="inline-check"
            title={t("Al dejar de escribir, el servidor revisa la sentencia sin ejecutarla. Los fallos quedan en su registro.")}
          >
            <input
              type="checkbox"
              checked={checksOn}
              onChange={(e) => {
                setChecksOn(e.target.checked);
                setChecksEnabled(production, e.target.checked);
                setEdited((n) => n + 1);
              }}
            />
            {t("Avisos")}
          </label>
        )}
        <ExportMenu onExport={exportResult} disabled={running || exporting || tx !== null} />
        <label className="inline-select" title={t("Tiempo máximo por consulta")}>
          {t("Límite")}
          <select value={timeoutMs} onChange={(e) => setTimeoutMs(Number(e.target.value))} disabled={running}>
            {(production ? TIMEOUTS.filter((o) => o.ms !== 0) : TIMEOUTS).map((o) => (
              <option key={o.ms} value={o.ms}>
                {t(o.label)}
              </option>
            ))}
          </select>
        </label>
        {canTransact && !readOnly && !tx && (
          <button
            onClick={() => void beginTx()}
            disabled={running || txBusy}
            title={t("Abre una transacción en una conexión aparte: ejecutas, revisas y decides si confirmar o revertir")}
          >
            {t("Transacción manual")}
          </button>
        )}
        {!readOnly && !tx && (
          <button
            onClick={() => void dryRun()}
            disabled={running}
            title={t("Ejecuta la consulta dentro de una transacción y la revierte (ROLLBACK): ves el efecto sin guardar nada")}
          >
            {t("Probar (ROLLBACK)")}
          </button>
        )}
        <ModeChip
          readOnly={readOnly}
          production={production}
          database={databaseOfSession(connId)}
          onSet={onSetReadOnly}
          onError={setError}
        />
        <span className="spacer" />
        <span className="chip chip-plain">
          <Icon name="database" size={13} /> {connName}
        </span>
      </div>

      {tx && (
        <div className={"tx-bar" + (tx.aborted ? " aborted" : "")}>
          <Icon name={tx.aborted ? "alert" : "lock"} size={14} />
          <strong>{t("Transacción abierta")}</strong>
          <span>
            {tx.aborted
              ? t("Hubo un error: solo se puede revertir.")
              : readOnly
                ? t("La sesión volvió a solo lectura: habilita la escritura para seguir, o revierte.")
                : t("{n} ejecuciones sin confirmar. Fuera de esta pestaña no se ven. Sin actividad durante {m} min se revierte sola.", {
                    n: tx.statements,
                    m: Math.round(tx.idleSeconds / 60),
                  })}
          </span>
          <span className="spacer" />
          <button className="primary small" disabled={running || txBusy || tx.aborted || readOnly} onClick={() => void finishTx(true)}>
            {t("Confirmar cambios")}
          </button>
          <button className="small" disabled={running || txBusy} onClick={() => void finishTx(false)}>
            {t("Revertir")}
          </button>
        </div>
      )}

      {scriptsOpen && (
        <ScriptsDialog
          currentText={editor.current?.getAll() ?? ""}
          suggestedName={file?.name ?? ""}
          onOpen={(name, content) => {
            editor.current?.setText(content);
            // un script de la carpeta no es un archivo "abierto" con ruta: Guardar vuelve a pedir destino
            setFile(null);
            onTitle(name);
            setNotice(t("Cargado {name}. Ctrl+Z recupera lo que había antes en el editor.", { name }));
            editor.current?.focus();
          }}
          onClose={() => setScriptsOpen(false)}
        />
      )}

      {paramAsk && (
        <ParamsDialog
          names={paramAsk.names}
          initial={lastParams.current}
          onSubmit={(values) => paramAsk.done(values)}
          onCancel={() => paramAsk.done(null)}
        />
      )}

      {danger && (
        <div className="modal-backdrop" onMouseDown={() => setDanger(null)}>
          <div className="modal wide" onMouseDown={(e) => e.stopPropagation()}>
            <h2>{t("Sentencia peligrosa")}</h2>
            <p>
              La escritura está habilitada en <strong>{connName}</strong>. Esta ejecución incluye:
            </p>
            <ul className="danger-list">
              {danger.dangers.map((d, i) => (
                <li key={i}>
                  <strong>{d.label}</strong>
                  <code>{d.statement}</code>
                </li>
              ))}
            </ul>
            <p className="muted">
              {t("Puedes probarla primero con ROLLBACK para ver cuántas filas afectaría sin guardar nada.")}
            </p>
            <div className="modal-actions">
              <button onClick={() => setDanger(null)}>{t("Cancelar")}</button>
              <span className="spacer" />
              {!tx && (
                <button
                  onClick={() => {
                    const text = danger.text;
                    setDanger(null);
                    void execute(text, false, true);
                  }}
                >
                  {t("Probar con ROLLBACK")}
                </button>
              )}
              <button
                className="danger"
                onClick={() => {
                  const text = danger.text;
                  setDanger(null);
                  void execute(text, true);
                }}
              >
                {t("Ejecutar de todos modos")}
              </button>
            </div>
          </div>
        </div>
      )}

      {historyOpen && (
        <div className="history-panel">
          <div className="history-head">
            <strong>{t("Historial")}</strong>
            <span className="muted">{t("Clic para cargar la consulta en el editor")}</span>
            <span className="spacer" />
            <label className="inline-check" title={t("Las consultas pueden contener datos sensibles; se guardan en este equipo sin cifrar")}>
              <input
                type="checkbox"
                checked={historyOn}
                onChange={(e) => {
                  setHistoryOn(e.target.checked);
                  setHistoryEnabled(e.target.checked);
                }}
              />
              {t("Guardar historial")}
            </label>
            <button
              className="small"
              disabled={history.length === 0}
              onClick={() => {
                clearHistory(profileId);
                setHistory([]);
              }}
            >
              <Icon name="trash" size={12} /> {t("Vaciar")}
            </button>
            <button className="ghost icon-btn" onClick={() => setHistoryOpen(false)} title={t("Cerrar")}>
              <Icon name="close" size={13} />
            </button>
          </div>
          {history.length === 0 && <div className="history-empty">{t("Todavía no hay consultas ejecutadas.")}</div>}
          <div className="history-list">
            {history.map((h) => (
              <button key={h.sql} className="history-item" onClick={() => pick(h)} title={h.sql}>
                <span className={"dot " + (h.ok ? "dot-ok" : "dot-bad")} />
                <code>{h.sql.replace(/\s+/g, " ")}</code>
                <span className="muted when">
                  {new Date(h.at).toLocaleString()}
                  {h.ms !== null ? ` · ${h.ms} ms` : ""}
                </span>
              </button>
            ))}
          </div>
        </div>
      )}

      <SqlEditor
        ref={editor}
        initialValue={initialSql ?? "SELECT 1;"}
        onChange={(text) => {
          setEdited((n) => n + 1);
          onTextChange?.(text);
        }}
        onRun={(all) => runner.current(all)}
        onFormat={() => formatter.current()}
        onSave={() => saver.current()}
        onGoto={goTo}
      />
      <div className="split-h" onMouseDown={startSplit} title={t("Arrastra para cambiar la altura del editor")} />

      {problem && (
        <div className="sql-problem" role="status">
          <Icon name="alert" size={13} />
          <span>{problem}</span>
        </div>
      )}

      {notice && (
        <div className="alert alert-ok">
          <Icon name="download" size={15} />
          <span>{notice}</span>
          <button className="ghost icon-btn" onClick={() => setNotice(null)} title={t("Cerrar")}>
            <Icon name="close" size={12} />
          </button>
        </div>
      )}

      {error && (
        <div className={"alert " + (soft ? "alert-warn" : "alert-error")}>
          <Icon name="alert" size={15} />
          <span>{error}</span>
        </div>
      )}

      {output && dry && (
        <div className="alert alert-ok">
          <Icon name="lock" size={15} />
          <span>{t("Ensayo: se ejecutó dentro de una transacción y se revirtió (ROLLBACK). No se guardó ningún cambio.")}</span>
        </div>
      )}

      {output && (
        <>
          {output.results.length > 1 && (
            <div className="subtabs">
              {output.results.map((r, i) => (
                <button key={i} className={i === active ? "active" : ""} onClick={() => setActive(i)}>
                  Resultado {i + 1}
                  {r.columns.length === 0 ? " (comando)" : ` (${r.totalRows.toLocaleString()}${r.totalIsLowerBound ? "+" : ""})`}
                </button>
              ))}
            </div>
          )}
          <div className="grid-host">
            {current && plan && <PlanTree plan={plan} raw={planText} />}
            {current && isPlan && !plan && (
              <pre className="plan">{current.rows.map((r) => r[0] ?? "").join("\n")}</pre>
            )}
            {current && !isPlan && <LocalResult key={`${active}:${current.columns.join("|")}`} result={current} />}
          </div>
        </>
      )}

      <div className="statusbar">
        {running && <span className="status-running">Ejecutando… {(elapsed / 1000).toFixed(1)} s</span>}
        {exporting && (
          <span className="status-running">
            {t("Exportando…")}{" "}
            <button className="danger small" onClick={cancel}>
              {t("Cancelar")}
            </button>
          </span>
        )}
        {!running && current && current.columns.length > 0 && !isPlan && (
          <span className="muted">
            {current.totalRows.toLocaleString()}
            {current.totalIsLowerBound ? "+" : ""} {t("filas")}
            {current.truncated ? t(" · mostrando las primeras {n}", { n: ROW_LIMIT.toLocaleString() }) : ""}
          </span>
        )}
        {!running && isPlan && <span className="muted">{t("Plan de ejecución")}</span>}
        {!running && !output && !error && (
          <span className="muted">{t("Ctrl+Enter ejecuta la sentencia del cursor · Ctrl+Mayús+Enter ejecuta todo")}</span>
        )}
        <span className="spacer" />
        {!running && current && !isPlan && defaultColumns(current) && (
          <button className="small" title={t("Ver este resultado como barras o línea")} onClick={() => setCharting(current)}>
            <Icon name="chart" size={12} /> {t("Gráfico")}
          </button>
        )}
        {pinnable && current && (
          <button
            className="small"
            title={t("Fijar este resultado para compararlo con otro después")}
            onClick={() => onPin(`${file?.name ?? "SQL"} · ${new Date().toLocaleTimeString()}`, current)}
          >
            <Icon name="pin" size={12} /> {t("Fijar resultado")}
          </button>
        )}
        {!running && output && <span className="muted">{output.elapsedMs} ms</span>}
      </div>
      {charting && <ChartDialog result={charting} onClose={() => setCharting(null)} />}
    </div>
  );
}

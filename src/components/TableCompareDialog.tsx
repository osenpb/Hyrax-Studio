import { useEffect, useMemo, useRef, useState } from "react";
import { api, errorText, type RelationInfo, type TableDiff } from "../api";
import DiffGrid from "./DiffGrid";
import Icon from "./Icon";
import { t } from "../i18n";

export interface TableRef {
  id: string;
  schema: string;
  table: string;
}

interface SessionOption {
  key: string;
  label: string;
}

interface Props {
  source: TableRef;
  sessions: SessionOption[];
  onClose: () => void;
}

const SHOWN = 2000;

export default function TableCompareDialog({ source, sessions, onClose }: Props) {
  const [targetId, setTargetId] = useState(source.id);
  const [schemas, setSchemas] = useState<string[] | null>(null);
  const [targetSchema, setTargetSchema] = useState(source.schema);
  const [tables, setTables] = useState<RelationInfo[] | null>(null);
  const [targetTable, setTargetTable] = useState("");
  const [sourceColumns, setSourceColumns] = useState<{ name: string; pk: boolean }[] | null>(null);
  const [targetColumns, setTargetColumns] = useState<string[] | null>(null);
  const [keys, setKeys] = useState<string[] | null>(null);
  const [running, setRunning] = useState(false);
  const [elapsed, setElapsed] = useState(0);
  const [diff, setDiff] = useState<TableDiff | null>(null);
  const [error, setError] = useState<string | null>(null);
  const cancelled = useRef(false);

  // columnas de la tabla de origen y su clave primaria (la clave por defecto)
  useEffect(() => {
    let off = false;
    api
      .tableStructure(source.id, source.schema, source.table)
      .then((st) => {
        if (off) return;
        setSourceColumns(st.columns.map((c) => ({ name: c.name, pk: c.isPrimaryKey })));
        const pk = st.columns.filter((c) => c.isPrimaryKey).map((c) => c.name);
        setKeys(pk);
      })
      .catch((e) => !off && setError(errorText(e)));
    return () => {
      off = true;
    };
  }, [source.id, source.schema, source.table]);

  useEffect(() => {
    let off = false;
    setSchemas(null);
    api
      .listSchemas(targetId)
      .then((list) => {
        if (off) return;
        const names = list.filter((s) => !s.isSystem).map((s) => s.name);
        setSchemas(names);
        setTargetSchema((cur) => (names.includes(cur) ? cur : names.includes("public") ? "public" : (names[0] ?? "")));
      })
      .catch((e) => !off && setError(errorText(e)));
    return () => {
      off = true;
    };
  }, [targetId]);

  useEffect(() => {
    if (!targetSchema || !schemas) return;
    let off = false;
    setTables(null);
    api
      .listRelations(targetId, targetSchema)
      .then((list) => {
        if (off) return;
        const usable = list.filter((r) => r.kind === "table" || r.kind === "view" || r.kind === "matview");
        setTables(usable);
        setTargetTable((cur) => (usable.some((r) => r.name === cur) ? cur : (usable.find((r) => r.name === source.table)?.name ?? usable[0]?.name ?? "")));
      })
      .catch((e) => !off && setError(errorText(e)));
    return () => {
      off = true;
    };
  }, [targetId, targetSchema, schemas, source.table]);

  useEffect(() => {
    if (!targetTable) {
      setTargetColumns(null);
      return;
    }
    let off = false;
    setTargetColumns(null);
    api
      .tableStructure(targetId, targetSchema, targetTable)
      .then((st) => !off && setTargetColumns(st.columns.map((c) => c.name)))
      .catch((e) => !off && setError(errorText(e)));
    return () => {
      off = true;
    };
  }, [targetId, targetSchema, targetTable]);

  const common = useMemo(
    () => (sourceColumns && targetColumns ? sourceColumns.map((c) => c.name).filter((n) => targetColumns.includes(n)) : []),
    [sourceColumns, targetColumns],
  );
  const activeKeys = (keys ?? []).filter((k) => common.includes(k));
  const same = targetId === source.id && targetSchema === source.schema && targetTable === source.table;
  const ready = !running && !same && activeKeys.length > 0 && common.length > 0;

  useEffect(() => {
    if (!running) return;
    const started = Date.now();
    setElapsed(0);
    const timer = setInterval(() => setElapsed(Date.now() - started), 250);
    return () => clearInterval(timer);
  }, [running]);

  const run = async () => {
    setRunning(true);
    setError(null);
    setDiff(null);
    cancelled.current = false;
    try {
      setDiff(await api.compareTables(source.id, source.schema, source.table, targetId, targetSchema, targetTable, activeKeys, SHOWN));
    } catch (e) {
      setError(cancelled.current ? t("Comparación cancelada.") : errorText(e));
    } finally {
      setRunning(false);
    }
  };

  const cancel = () => {
    cancelled.current = true;
    for (const id of new Set([source.id, targetId])) api.cancelQuery(id).catch(() => undefined);
  };

  const rows = diff?.rows.map((r) => ({ ...r, changed: new Set(r.changed) })) ?? [];

  return (
    <div className="modal-backdrop" onMouseDown={() => !running && onClose()}>
      <div
        className="modal compare-dialog"
        role="dialog"
        aria-label={t("Comparar tablas completas")}
        onMouseDown={(e) => e.stopPropagation()}
        onKeyDown={(e) => e.key === "Escape" && !running && onClose()}
      >
        <div className="rowform-head">
          <h2>{t("Comparar tablas completas")}</h2>
          <span className="spacer" />
          <button className="ghost icon-btn" onClick={onClose} disabled={running} title={t("Cerrar")}>
            <Icon name="close" size={14} />
          </button>
        </div>
        <p className="muted">
          {t("Lee las dos tablas enteras, ordenadas por la clave, y empareja las filas sin cargarlas en memoria: sirve para tablas de millones de filas. Solo se lee; los valores se comparan como texto.")}
        </p>

        <div className="compare-pickers">
          <span className="chip chip-plain">
            <Icon name="table" size={13} /> A · {source.schema}.{source.table}
          </span>
          <label className="inline-select">
            B · {t("Conexión y base")}
            <select value={targetId} onChange={(e) => setTargetId(e.target.value)} disabled={running}>
              {sessions.map((s) => (
                <option key={s.key} value={s.key}>
                  {s.label}
                </option>
              ))}
            </select>
          </label>
          <label className="inline-select">
            {t("Schema")}
            <select value={targetSchema} onChange={(e) => setTargetSchema(e.target.value)} disabled={running || !schemas}>
              {(schemas ?? [targetSchema]).map((s) => (
                <option key={s} value={s}>
                  {s}
                </option>
              ))}
            </select>
          </label>
          <label className="inline-select">
            {t("Tabla")}
            <select value={targetTable} onChange={(e) => setTargetTable(e.target.value)} disabled={running || !tables}>
              {(tables ?? []).map((r) => (
                <option key={r.name} value={r.name}>
                  {r.name}
                </option>
              ))}
            </select>
          </label>
        </div>

        {common.length > 0 && (
          <div className="compare-keys">
            <span className="muted">{t("Columnas clave (identifican cada fila; no pueden tener NULL):")}</span>
            {common.map((c) => (
              <label key={c} className="inline-check">
                <input
                  type="checkbox"
                  checked={activeKeys.includes(c)}
                  disabled={running}
                  onChange={(e) => setKeys((k) => (e.target.checked ? [...(k ?? []), c] : (k ?? []).filter((x) => x !== c)))}
                />
                {c}
              </label>
            ))}
          </div>
        )}
        {targetColumns && sourceColumns && common.length === 0 && (
          <div className="alert alert-warn">{t("Las dos tablas no tienen columnas en común.")}</div>
        )}
        {same && <div className="alert alert-warn">{t("Elige una tabla distinta de la de origen.")}</div>}
        {keys !== null && keys.length === 0 && common.length > 0 && (
          <div className="alert alert-warn">{t("La tabla de origen no tiene clave primaria: marca las columnas que identifican cada fila.")}</div>
        )}

        <div className="row">
          <button className="primary" disabled={!ready} onClick={() => void run()}>
            <Icon name="compare" size={13} /> {t("Comparar")}
          </button>
          {running && (
            <>
              <button onClick={cancel}>{t("Cancelar")}</button>
              <span className="muted">{t("Comparando… {s} s", { s: Math.floor(elapsed / 1000) })}</span>
            </>
          )}
        </div>

        {error && <div className="alert alert-error">{error}</div>}

        {diff && (
          <>
            <div className="muted">
              {t("Filas leídas: {a} en A y {b} en B.", { a: diff.scannedA.toLocaleString(), b: diff.scannedB.toLocaleString() })}
            </div>
            {(diff.onlyInA.length > 0 || diff.onlyInB.length > 0) && (
              <div className="alert alert-warn">
                <Icon name="alert" size={15} />
                <span>
                  {t("Columnas que no se comparan:")}{" "}
                  {[...diff.onlyInA.map((c) => `${c} (${t("solo A")})`), ...diff.onlyInB.map((c) => `${c} (${t("solo B")})`)].join(", ")}
                </span>
              </div>
            )}
            {diff.duplicateKeys > 0 && (
              <div className="alert alert-warn">
                <Icon name="alert" size={15} />
                <span>
                  {t("Hay {n} claves repetidas: la clave elegida no identifica cada fila de forma única y el resultado puede ser engañoso.", {
                    n: diff.duplicateKeys.toLocaleString(),
                  })}
                </span>
              </div>
            )}
            {diff.truncated && (
              <div className="alert alert-warn">
                <Icon name="alert" size={15} />
                <span>{t("Hay más diferencias de las que se muestran; los totales sí cuentan todas.")}</span>
              </div>
            )}
            <DiffGrid columns={diff.columns} rows={rows} counts={diff.counts} />
          </>
        )}
      </div>
    </div>
  );
}

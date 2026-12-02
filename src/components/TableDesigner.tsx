import { useEffect, useState } from "react";
import { api, errorText } from "../api";
import { copyText } from "../clipboard";
import {
  alterSql,
  columnFrom,
  COMMON_TYPES,
  createSql,
  designProblem,
  emptyColumn,
  type Design,
  type DesignColumn,
  type DesignForeignKey,
  type DesignIndex,
} from "../tableDesign";
import Icon from "./Icon";
import { t } from "../i18n";

interface Props {
  connId: string;
  schema: string;
  /** La tabla que se modifica; sin ella se diseña una nueva. */
  table?: string;
  /** Lleva el SQL generado a un editor, donde se revisa y se ejecuta con las protecciones de siempre. */
  onOpenSql: (sql: string) => void;
  onClose: () => void;
}

const newTable = (schema: string): Design => ({
  schema,
  table: "",
  columns: [{ ...emptyColumn(), name: "id", type: "bigserial", notNull: true, primary: true }, emptyColumn()],
  indexes: [],
  foreignKeys: [],
});

export default function TableDesigner({ connId, schema, table, onOpenSql, onClose }: Props) {
  const [design, setDesign] = useState<Design | null>(table ? null : newTable(schema));
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    if (!table) return;
    let cancelled = false;
    api
      .listColumns(connId, schema, table)
      .then((columns) => {
        if (!cancelled) setDesign({ schema, table, columns: columns.map(columnFrom), indexes: [], foreignKeys: [] });
      })
      .catch((e) => !cancelled && setError(errorText(e)));
    return () => {
      cancelled = true;
    };
  }, [connId, schema, table]);

  const problem = design ? designProblem(design) : null;
  const sql = design && !problem ? (table ? alterSql(table, design) : createSql(design)) : "";
  const hadPrimary = design?.columns.some((c) => c.original?.isPrimaryKey) ?? false;

  const change = (patch: Partial<Design>) => setDesign((d) => d && { ...d, ...patch });
  const column = (i: number, patch: Partial<DesignColumn>) =>
    change({ columns: design!.columns.map((c, n) => (n === i ? { ...c, ...patch } : c)) });
  const index = (i: number, patch: Partial<DesignIndex>) =>
    change({ indexes: design!.indexes.map((c, n) => (n === i ? { ...c, ...patch } : c)) });
  const foreign = (i: number, patch: Partial<DesignForeignKey>) =>
    change({ foreignKeys: design!.foreignKeys.map((c, n) => (n === i ? { ...c, ...patch } : c)) });

  const removeColumn = (i: number) => {
    const target = design!.columns[i];
    if (target.original) column(i, { dropped: !target.dropped });
    else change({ columns: design!.columns.filter((_, n) => n !== i) });
  };

  return (
    <div className="modal-backdrop" onMouseDown={onClose}>
      <div
        className="modal table-designer"
        role="dialog"
        aria-label={table ? t("Modificar tabla") : t("Nueva tabla")}
        onMouseDown={(e) => e.stopPropagation()}
      >
        <h2>{table ? `${t("Modificar tabla")} ${schema}.${table}` : `${t("Nueva tabla")} · ${schema}`}</h2>
        {error && <div className="alert alert-error">{error}</div>}
        {!design && !error && <p className="muted">{t("Cargando…")}</p>}
        {design && (
          <>
            <label className="design-name">
              {t("Nombre de la tabla")}
              <input autoFocus={!table} value={design.table} onChange={(e) => change({ table: e.target.value })} />
            </label>

            <datalist id="design-types">
              {COMMON_TYPES.map((type) => (
                <option key={type} value={type} />
              ))}
            </datalist>
            <table className="design-grid">
              <thead>
                <tr>
                  <th>{t("Columna")}</th>
                  <th>{t("Tipo")}</th>
                  <th>NOT NULL</th>
                  <th>{t("Por omisión")}</th>
                  <th title={hadPrimary ? t("La clave primaria que ya existe se cambia a mano") : undefined}>PK</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {design.columns.map((c, i) => (
                  <tr key={i} className={c.dropped ? "dropped" : c.original ? "" : "added"}>
                    <td>
                      <input aria-label={t("Nombre de la columna {n}", { n: i + 1 })} value={c.name} disabled={c.dropped} onChange={(e) => column(i, { name: e.target.value })} />
                    </td>
                    <td>
                      <input aria-label={t("Tipo de la columna {n}", { n: i + 1 })} list="design-types" value={c.type} disabled={c.dropped} onChange={(e) => column(i, { type: e.target.value })} />
                    </td>
                    <td>
                      <input type="checkbox" aria-label={`NOT NULL ${i + 1}`} checked={c.notNull} disabled={c.dropped} onChange={(e) => column(i, { notNull: e.target.checked })} />
                    </td>
                    <td>
                      <input aria-label={t("Valor por omisión de la columna {n}", { n: i + 1 })} value={c.def} disabled={c.dropped} onChange={(e) => column(i, { def: e.target.value })} />
                    </td>
                    <td>
                      <input type="checkbox" aria-label={`PK ${i + 1}`} checked={c.primary} disabled={c.dropped || hadPrimary} onChange={(e) => column(i, { primary: e.target.checked, notNull: e.target.checked || c.notNull })} />
                    </td>
                    <td>
                      <button className="ghost icon-btn" title={c.dropped ? t("Conservar la columna") : t("Quitar la columna")} onClick={() => removeColumn(i)}>
                        <Icon name={c.dropped ? "refresh" : "trash"} size={12} />
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>

            {design.indexes.map((x, i) => (
              <div key={i} className="design-row">
                <strong>{t("Índice")}</strong>
                <input aria-label={t("Columnas del índice {n}", { n: i + 1 })} placeholder={t("columnas separadas por comas")} value={x.columns} onChange={(e) => index(i, { columns: e.target.value })} />
                <label className="inline-check">
                  <input type="checkbox" checked={x.unique} onChange={(e) => index(i, { unique: e.target.checked })} /> {t("Único")}
                </label>
                <button className="ghost icon-btn" title={t("Quitar")} onClick={() => change({ indexes: design.indexes.filter((_, n) => n !== i) })}>
                  <Icon name="trash" size={12} />
                </button>
              </div>
            ))}
            {design.foreignKeys.map((f, i) => (
              <div key={i} className="design-row">
                <strong>{t("Clave foránea")}</strong>
                <input aria-label={t("Columnas de la clave foránea {n}", { n: i + 1 })} placeholder={t("columnas separadas por comas")} value={f.columns} onChange={(e) => foreign(i, { columns: e.target.value })} />
                <span>→</span>
                <input aria-label={t("Tabla referenciada {n}", { n: i + 1 })} placeholder={t("schema.tabla")} value={f.refTable} onChange={(e) => foreign(i, { refTable: e.target.value })} />
                <input aria-label={t("Columnas referenciadas {n}", { n: i + 1 })} placeholder={t("columnas (vacío: su PK)")} value={f.refColumns} onChange={(e) => foreign(i, { refColumns: e.target.value })} />
                <select aria-label={t("Al borrar {n}", { n: i + 1 })} value={f.onDelete} onChange={(e) => foreign(i, { onDelete: e.target.value as DesignForeignKey["onDelete"] })}>
                  <option value="">ON DELETE —</option>
                  <option value="CASCADE">CASCADE</option>
                  <option value="SET NULL">SET NULL</option>
                  <option value="RESTRICT">RESTRICT</option>
                </select>
                <button className="ghost icon-btn" title={t("Quitar")} onClick={() => change({ foreignKeys: design.foreignKeys.filter((_, n) => n !== i) })}>
                  <Icon name="trash" size={12} />
                </button>
              </div>
            ))}
            <div className="design-row">
              <button className="small" onClick={() => change({ columns: [...design.columns, emptyColumn()] })}>
                <Icon name="plus" size={12} /> {t("Columna")}
              </button>
              <button className="small" onClick={() => change({ indexes: [...design.indexes, { columns: "", unique: false }] })}>
                <Icon name="plus" size={12} /> {t("Índice")}
              </button>
              <button className="small" onClick={() => change({ foreignKeys: [...design.foreignKeys, { columns: "", refTable: "", refColumns: "", onDelete: "" }] })}>
                <Icon name="plus" size={12} /> {t("Clave foránea")}
              </button>
            </div>

            {problem ? <p className="muted">{t(problem)}</p> : <pre className="design-sql">{sql || t("Sin cambios.")}</pre>}
          </>
        )}
        <div className="modal-actions">
          <button onClick={onClose}>{t("Cancelar")}</button>
          <span className="spacer" />
          <button disabled={!sql} onClick={() => void copyText(sql).then(setCopied)}>
            <Icon name="copy" size={12} /> {copied ? t("Copiado") : t("Copiar")}
          </button>
          <button className="primary" disabled={!sql} onClick={() => onOpenSql(sql)} title={t("No se ejecuta nada: revísalo y ejecútalo desde el editor")}>
            {t("Abrir en el editor SQL")}
          </button>
        </div>
      </div>
    </div>
  );
}

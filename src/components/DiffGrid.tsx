import { useState } from "react";
import type { DiffKind } from "../compare";
import { t } from "../i18n";

type Cell = string | null;

export interface GridRow {
  kind: DiffKind;
  a: Cell[] | null;
  b: Cell[] | null;
  /** Posiciones de las columnas que cambian (solo en las filas modificadas). */
  changed: { has(index: number): boolean };
}

interface Props {
  columns: string[];
  rows: GridRow[];
  /** Total de cada tipo; puede ser mayor que las filas recibidas si la lista viene recortada. */
  counts: Record<DiffKind, number>;
}

const SHOW_LIMIT = 2000;

const LABEL: Record<DiffKind, string> = {
  added: "añadidas",
  removed: "eliminadas",
  changed: "modificadas",
  same: "iguales",
};

/** Resumen por tipo y tabla de diferencias (las iguales solo se muestran si se piden). */
export default function DiffGrid({ columns, rows, counts }: Props) {
  const [show, setShow] = useState<Record<DiffKind, boolean>>({ added: true, removed: true, changed: true, same: false });
  const visible = rows.filter((r) => show[r.kind]);
  return (
    <>
      <div className="compare-summary">
        {(Object.keys(LABEL) as DiffKind[]).map((kind) => (
          <label key={kind} className={"diff-chip diff-" + kind}>
            <input type="checkbox" checked={show[kind]} onChange={(e) => setShow((s) => ({ ...s, [kind]: e.target.checked }))} />
            {counts[kind].toLocaleString()} {t(LABEL[kind])}
          </label>
        ))}
      </div>
      <div className="compare-table grid-scroll">
        <table className="grid">
          <thead>
            <tr>
              <th className="rownum" />
              {columns.map((c) => (
                <th key={c}>{c}</th>
              ))}
            </tr>
          </thead>
          <tbody>
            {visible.slice(0, SHOW_LIMIT).map((row, r) => {
              const cells = row.b ?? row.a ?? [];
              return (
                <tr key={r} className={"diff-row diff-" + row.kind}>
                  <td className="rownum">{{ added: "+", removed: "−", changed: "≠", same: "=" }[row.kind]}</td>
                  {cells.map((value, i) => {
                    const before = row.a?.[i] ?? null;
                    const differs = row.kind === "changed" && row.changed.has(i);
                    return (
                      <td key={i} className={differs ? "diff-cell" : value === null ? "null" : ""}>
                        {differs ? (
                          <>
                            <span className="diff-old">{before === null ? "NULL" : before}</span>
                            {" → "}
                            <span className="diff-new">{value === null ? "NULL" : value}</span>
                          </>
                        ) : value === null ? (
                          "NULL"
                        ) : (
                          value
                        )}
                      </td>
                    );
                  })}
                </tr>
              );
            })}
          </tbody>
        </table>
        {visible.length === 0 && <div className="grid-empty">{t("No hay filas con los filtros elegidos.")}</div>}
        {visible.length > SHOW_LIMIT && (
          <div className="grid-empty">
            {t("Se muestran las primeras {n} de {total} filas.", { n: SHOW_LIMIT.toLocaleString(), total: visible.length.toLocaleString() })}
          </div>
        )}
      </div>
    </>
  );
}

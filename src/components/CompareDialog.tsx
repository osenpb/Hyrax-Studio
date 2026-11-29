import { useMemo, useState } from "react";
import type { ResultSet } from "../api";
import { diffResults } from "../compare";
import DiffGrid from "./DiffGrid";
import Icon from "./Icon";
import { t } from "../i18n";

export interface Pin {
  id: number;
  label: string;
  result: ResultSet;
  at: number;
}

interface Props {
  pins: Pin[];
  onRemove: (id: number) => void;
  onClose: () => void;
}

export default function CompareDialog({ pins, onRemove, onClose }: Props) {
  const [aId, setAId] = useState<number | null>(pins[0]?.id ?? null);
  const [bId, setBId] = useState<number | null>(pins[1]?.id ?? pins[0]?.id ?? null);
  const [keys, setKeys] = useState<string[]>([]);

  const a = pins.find((p) => p.id === aId) ?? null;
  const b = pins.find((p) => p.id === bId) ?? null;

  const common = useMemo(
    () => (a && b ? a.result.columns.filter((c) => b.result.columns.includes(c)) : []),
    [a, b],
  );
  const activeKeys = keys.filter((k) => common.includes(k));

  const diff = useMemo(
    () => (a && b ? diffResults(a.result, b.result, activeKeys) : null),
    [a, b, activeKeys.join("\u0000")],
  );
  const partial = (a?.result.truncated || b?.result.truncated) ?? false;

  return (
    <div className="modal-backdrop" onMouseDown={onClose}>
      <div className="modal compare-dialog" role="dialog" aria-label={t("Comparar resultados")} onMouseDown={(e) => e.stopPropagation()}>
        <div className="rowform-head">
          <h2>{t("Comparar resultados")}</h2>
          <span className="spacer" />
          <button className="ghost icon-btn" onClick={onClose} title={t("Cerrar")}>
            <Icon name="close" size={14} />
          </button>
        </div>

        {pins.length < 2 && (
          <p className="muted">
            Fija al menos dos resultados con «Fijar resultado» (en el editor SQL) o «Fijar» (en una tabla) y vuelve aquí.
            {pins.length === 1 && " Ya hay uno fijado."}
          </p>
        )}

        {pins.length > 0 && (
          <div className="compare-pickers">
            {(
              [
                [t("A (referencia)"), aId, setAId],
                [t("B (nuevo)"), bId, setBId],
              ] as const
            ).map(([label, value, set]) => (
              <label key={label} className="inline-select">
                {label}
                <select aria-label={label} value={value ?? ""} onChange={(e) => set(Number(e.target.value))}>
                  {pins.map((p) => (
                    <option key={p.id} value={p.id}>
                      {p.label} ({p.result.rows.length.toLocaleString()} {t("filas")})
                    </option>
                  ))}
                </select>
              </label>
            ))}
          </div>
        )}

        {a && b && (
          <>
            <div className="compare-keys">
              <span className="muted">{t("Columnas clave (para emparejar filas; sin clave se comparan filas completas):")}</span>
              {common.map((c) => (
                <label key={c} className="inline-check">
                  <input
                    type="checkbox"
                    checked={activeKeys.includes(c)}
                    onChange={(e) => setKeys((k) => (e.target.checked ? [...k, c] : k.filter((x) => x !== c)))}
                  />
                  {c}
                </label>
              ))}
              {common.length === 0 && <span className="alert-inline">{t("Los dos resultados no tienen columnas en común.")}</span>}
            </div>

            {partial && (
              <div className="alert alert-warn">
                <Icon name="alert" size={15} />
                <span>{t("Alguno de los resultados está truncado: la comparación solo cubre las filas que se cargaron.")}</span>
              </div>
            )}
            {diff && (diff.onlyInA.length > 0 || diff.onlyInB.length > 0) && (
              <div className="alert alert-warn">
                <Icon name="alert" size={15} />
                <span>
                  {t("Columnas que no se comparan:")}{" "}
                  {[...diff.onlyInA.map((c) => `${c} (${t("solo A")})`), ...diff.onlyInB.map((c) => `${c} (${t("solo B")})`)].join(", ")}
                </span>
              </div>
            )}
            {diff && diff.duplicateKeys > 0 && (
              <div className="alert alert-warn">
                <Icon name="alert" size={15} />
                <span>
                  {t("Hay {n} claves repetidas: la clave elegida no identifica cada fila de forma única y el resultado puede ser engañoso.", {
                    n: diff.duplicateKeys,
                  })}
                </span>
              </div>
            )}

            {diff && <DiffGrid columns={diff.columns} rows={diff.rows} counts={diff.counts} />}
          </>
        )}

        {pins.length > 0 && (
          <div className="compare-pins">
            <span className="muted">{t("Resultados fijados:")}</span>
            {pins.map((p) => (
              <span key={p.id} className="pin-chip">
                {p.label}
                <button className="ghost icon-btn" title={t("Quitar")} onClick={() => onRemove(p.id)}>
                  <Icon name="close" size={10} />
                </button>
              </span>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}

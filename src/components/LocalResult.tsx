import { useMemo, useState } from "react";
import type { ResultSet, SortKey } from "../api";
import { localRows, nextSorts } from "../localRows";
import ResultGrid from "./ResultGrid";
import { t } from "../i18n";

/** Un resultado del editor SQL que se puede ordenar y filtrar sin volver a ejecutar la consulta. */
export default function LocalResult({ result }: { result: ResultSet }) {
  const [sorts, setSorts] = useState<SortKey[]>([]);
  const [filters, setFilters] = useState<Record<string, string>>({});
  const view = useMemo(() => {
    const rows = localRows(result.columns, result.rows, filters, sorts);
    return rows === result.rows ? result : { ...result, rows };
  }, [result, filters, sorts]);

  return (
    <>
      {view !== result && (
        <div className="local-view" role="status">
          <span>
            {t("{shown} de {total} filas cargadas", {
              shown: view.rows.length.toLocaleString(),
              total: result.rows.length.toLocaleString(),
            })}
          </span>
          {result.truncated && <span className="local-view-warn">{t("El resultado está recortado: las filas no cargadas quedan fuera.")}</span>}
          <span className="spacer" />
          <button
            className="ghost small"
            onClick={() => {
              setSorts([]);
              setFilters({});
            }}
          >
            {t("Quitar orden y filtros")}
          </button>
        </div>
      )}
      <ResultGrid
        result={view}
        layoutKey={result}
        sorts={sorts}
        onSort={(column, additive) => setSorts((prev) => nextSorts(prev, column, additive))}
        filters={filters}
        onFilterChange={(column, value) => setFilters((prev) => ({ ...prev, [column]: value }))}
      />
    </>
  );
}

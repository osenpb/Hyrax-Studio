import type { ReactNode } from "react";
import { t } from "../i18n";

export interface TableRow {
  key: string;
  cells: string[];
  actions?: ReactNode;
}

export default function KvTable({ head, rows, footer }: { head: string[]; rows: TableRow[]; footer?: ReactNode }) {
  return (
    <div className="kv-table-wrap">
      <table className="kv-table">
        <thead>
          <tr>
            {head.map((h) => (
              <th key={h}>{h}</th>
            ))}
            <th />
          </tr>
        </thead>
        <tbody>
          {rows.map((row) => (
            <tr key={row.key}>
              {row.cells.map((cell, i) => (
                <td key={i}>
                  <code>{cell}</code>
                </td>
              ))}
              <td className="kv-actions">{row.actions}</td>
            </tr>
          ))}
          {rows.length === 0 && (
            <tr>
              <td colSpan={head.length + 1} className="muted">
                {t("Sin elementos")}
              </td>
            </tr>
          )}
        </tbody>
      </table>
      {footer && <div className="kv-footer">{footer}</div>}
    </div>
  );
}

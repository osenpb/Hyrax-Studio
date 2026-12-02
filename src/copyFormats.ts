type Cell = string | null;

const PLAIN_NUMBER = /^-?(0|[1-9]\d*)(\.\d+)?$/;
const NUMERIC_TYPE = /^(smallint|integer|bigint|numeric|decimal|real|double precision)\b(?!.*\[)/i;

export const quoteName = (name: string) => `"${name.replace(/"/g, '""')}"`;

/**
 * Un valor como literal de SQL. Solo se escribe sin comillas cuando se sabe que la columna es numérica: entre
 * comillas, PostgreSQL y SQLite convierten el texto al tipo de la columna, y al revés fallaría.
 */
export function sqlLiteral(value: Cell, type?: string): string {
  if (value === null) return "NULL";
  if (type && NUMERIC_TYPE.test(type) && PLAIN_NUMBER.test(value)) return value;
  return `'${value.replace(/'/g, "''")}'`;
}

/** Un `INSERT` con todas las filas. Sin tabla conocida (resultado de una consulta) queda `tabla` para cambiarla. */
export function toInsert(columns: string[], rows: Cell[][], table = "tabla", types?: Record<string, string>): string {
  if (rows.length === 0 || columns.length === 0) return "";
  const lines = rows.map((row) => `  (${columns.map((c, i) => sqlLiteral(row[i] ?? null, types?.[c])).join(", ")})`);
  return `INSERT INTO ${table} (${columns.map(quoteName).join(", ")}) VALUES\n${lines.join(",\n")};`;
}

const markdownCell = (value: Cell) =>
  value === null ? "NULL" : value.replace(/\|/g, "\\|").replace(/\r\n|\r|\n/g, "<br>");

export function toMarkdown(columns: string[], rows: Cell[][]): string {
  const line = (cells: string[]) => `| ${cells.join(" | ")} |`;
  return [line(columns.map(markdownCell)), line(columns.map(() => "---")), ...rows.map((r) => line(r.map(markdownCell)))].join("\n");
}

/** Los valores de una columna listos para `IN (…)`: sin repetidos y sin NULL, que dentro de `IN` nunca coincide. */
export function toInList(values: Cell[], type?: string): string {
  const unique = [...new Set(values.filter((v): v is string => v !== null))];
  return unique.length === 0 ? "" : `(${unique.map((v) => sqlLiteral(v, type)).join(", ")})`;
}

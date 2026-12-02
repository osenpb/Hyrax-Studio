import type { ColumnInfo } from "./api";
import { quoteName } from "./copyFormats";

/** Una columna en el diseñador. `original` es la que ya existe en la tabla; sin ella, la columna es nueva. */
export interface DesignColumn {
  original?: ColumnInfo;
  name: string;
  type: string;
  notNull: boolean;
  /** Expresión SQL tal cual (`now()`, `'activo'`, `0`); vacía, sin valor por omisión. */
  def: string;
  primary: boolean;
  dropped: boolean;
}

export interface DesignIndex {
  columns: string;
  unique: boolean;
}

export interface DesignForeignKey {
  columns: string;
  /** `tabla` o `schema.tabla`. */
  refTable: string;
  refColumns: string;
  onDelete: "" | "CASCADE" | "SET NULL" | "RESTRICT";
}

export interface Design {
  schema: string;
  table: string;
  columns: DesignColumn[];
  indexes: DesignIndex[];
  foreignKeys: DesignForeignKey[];
}

export const emptyColumn = (): DesignColumn => ({ name: "", type: "text", notNull: false, def: "", primary: false, dropped: false });

export const columnFrom = (c: ColumnInfo): DesignColumn => ({
  original: c,
  name: c.name,
  type: c.dataType,
  notNull: !c.nullable,
  def: c.default ?? "",
  primary: c.isPrimaryKey,
  dropped: false,
});

/** Tipos que se ofrecen al escribir; se puede poner cualquier otro. */
export const COMMON_TYPES = [
  "bigint", "integer", "smallint", "bigserial", "serial", "numeric(12,2)", "double precision", "boolean",
  "text", "varchar(255)", "uuid", "date", "timestamptz", "timestamp", "time", "interval", "jsonb", "bytea", "text[]",
];

/** Lo que falta para poder generar el SQL. Las frases son claves de traducción. */
export type DesignProblem =
  | "Falta el nombre de la tabla."
  | "Cada columna necesita nombre y tipo."
  | "Hay columnas con el mismo nombre."
  | "La tabla necesita al menos una columna."
  | "Cada índice necesita al menos una columna."
  | "Cada clave foránea necesita sus columnas y la tabla a la que apunta.";

const list = (text: string) => text.split(",").map((c) => c.trim()).filter(Boolean);
const names = (text: string) => list(text).map(quoteName).join(", ");

export function designProblem(design: Design): DesignProblem | null {
  if (!design.table.trim()) return "Falta el nombre de la tabla.";
  const kept = design.columns.filter((c) => !c.dropped);
  if (kept.length === 0) return "La tabla necesita al menos una columna.";
  if (kept.some((c) => !c.name.trim() || !c.type.trim())) return "Cada columna necesita nombre y tipo.";
  if (new Set(kept.map((c) => c.name.trim())).size !== kept.length) return "Hay columnas con el mismo nombre.";
  if (design.indexes.some((i) => list(i.columns).length === 0)) return "Cada índice necesita al menos una columna.";
  if (design.foreignKeys.some((f) => list(f.columns).length === 0 || !f.refTable.trim())) {
    return "Cada clave foránea necesita sus columnas y la tabla a la que apunta.";
  }
  return null;
}

const qualified = (schema: string, table: string) => `${quoteName(schema)}.${quoteName(table)}`;

function columnClause(c: DesignColumn): string {
  const parts = [quoteName(c.name.trim()), c.type.trim()];
  if (c.notNull) parts.push("NOT NULL");
  if (c.def.trim()) parts.push(`DEFAULT ${c.def.trim()}`);
  return parts.join(" ");
}

function indexSql(design: Design, table: string): string[] {
  return design.indexes.map((i) => `CREATE ${i.unique ? "UNIQUE " : ""}INDEX ON ${table} (${names(i.columns)});`);
}

function foreignKeySql(design: Design, table: string): string[] {
  return design.foreignKeys.map((f) => {
    const target = f.refTable.trim().split(".").map((p) => quoteName(p.trim()));
    const reference = target.length === 1 ? `${quoteName(design.schema)}.${target[0]}` : target.join(".");
    const refColumns = list(f.refColumns).length > 0 ? ` (${names(f.refColumns)})` : "";
    const onDelete = f.onDelete ? ` ON DELETE ${f.onDelete}` : "";
    return `ALTER TABLE ${table} ADD FOREIGN KEY (${names(f.columns)}) REFERENCES ${reference}${refColumns}${onDelete};`;
  });
}

export function createSql(design: Design): string {
  const table = qualified(design.schema, design.table.trim());
  const columns = design.columns.filter((c) => !c.dropped);
  const primary = columns.filter((c) => c.primary).map((c) => quoteName(c.name.trim()));
  const body = columns.map((c) => `  ${columnClause(c)}`);
  if (primary.length > 0) body.push(`  PRIMARY KEY (${primary.join(", ")})`);
  return [`CREATE TABLE ${table} (\n${body.join(",\n")}\n);`, ...indexSql(design, table), ...foreignKeySql(design, table)].join("\n");
}

/** Los cambios para llevar la tabla `original` a lo diseñado; vacío si no cambió nada. */
export function alterSql(original: string, design: Design): string {
  const statements: string[] = [];
  const renamed = design.table.trim() !== original;
  const table = qualified(design.schema, design.table.trim());
  if (renamed) statements.push(`ALTER TABLE ${qualified(design.schema, original)} RENAME TO ${quoteName(design.table.trim())};`);
  const alter = (rest: string) => statements.push(`ALTER TABLE ${table} ${rest};`);

  for (const c of design.columns) {
    if (c.original && c.dropped) alter(`DROP COLUMN ${quoteName(c.original.name)}`);
  }
  for (const c of design.columns) {
    const before = c.original;
    if (!before || c.dropped) continue;
    const name = quoteName(c.name.trim());
    if (c.name.trim() !== before.name) alter(`RENAME COLUMN ${quoteName(before.name)} TO ${name}`);
    const type = c.type.trim();
    const def = c.def.trim();
    const retyped = type !== before.dataType;
    const redefaulted = def !== (before.default ?? "");
    // El valor por omisión antiguo puede no convertirse al tipo nuevo: si de todas formas cambia, se quita antes.
    const dropFirst = retyped && redefaulted && before.default !== null;
    if (dropFirst) alter(`ALTER COLUMN ${name} DROP DEFAULT`);
    if (retyped) alter(`ALTER COLUMN ${name} TYPE ${type} USING ${name}::${type}`);
    if (c.notNull !== !before.nullable) alter(`ALTER COLUMN ${name} ${c.notNull ? "SET" : "DROP"} NOT NULL`);
    if (redefaulted && (def || !dropFirst)) alter(`ALTER COLUMN ${name} ${def ? `SET DEFAULT ${def}` : "DROP DEFAULT"}`);
  }
  const added = design.columns.filter((c) => !c.original && !c.dropped);
  for (const c of added) alter(`ADD COLUMN ${columnClause(c)}`);
  // Cambiar una clave primaria que ya existe obliga a soltar la restricción: eso se hace a mano.
  const hadPrimary = design.columns.some((c) => c.original?.isPrimaryKey);
  const primary = design.columns.filter((c) => c.primary && !c.dropped).map((c) => quoteName(c.name.trim()));
  if (!hadPrimary && primary.length > 0) alter(`ADD PRIMARY KEY (${primary.join(", ")})`);

  return [...statements, ...indexSql(design, table), ...foreignKeySql(design, table)].join("\n");
}

// Redacción de los cambios de la comparación de esquemas y armado del script que los aplica al destino.

import type { SchemaChange } from "./api";
import { t } from "./i18n";

const ACTION: Record<string, string> = { create: "Crear", drop: "Eliminar", alter: "Modificar", manual: "Revisar a mano" };
const KIND: Record<string, string> = {
  table: "tabla",
  column: "columna",
  constraint: "restricción",
  index: "índice",
  trigger: "trigger",
  view: "vista",
  function: "función",
  type: "tipo",
  sequence: "secuencia",
  comment: "comentario",
};
const WARNING: Record<string, string> = {
  not_null_no_default: "Columna NOT NULL sin valor por omisión: falla si la tabla ya tiene filas.",
  type_change: "Cambiar el tipo reescribe la tabla y puede rechazar o alterar datos.",
  set_not_null: "Falla si hay filas con NULL en esa columna.",
  view_replace: "CREATE OR REPLACE falla si cambian las columnas de la vista; en ese caso hay que borrarla y crearla de nuevo.",
  function_replace: "Falla si cambia el tipo que devuelve; en ese caso hay que borrarla y crearla de nuevo.",
  enum_add: "El valor nuevo no se puede usar en la misma transacción que lo añade.",
  manual_table_kind: "El tipo de tabla (sin registro, particionada) difiere y no se puede cambiar con ALTER: hay que recrearla a mano.",
  manual_generated: "La columna es generada y su expresión o su condición difiere: hay que recrearla a mano.",
  manual_collation: "El cotejamiento de la columna difiere: hay que cambiarlo a mano.",
  manual_enum_remove: "PostgreSQL no permite quitar valores de un enum: hay que recrear el tipo.",
  manual_type: "La definición del tipo difiere; la del origen está en el comentario. Hay que cambiarlo a mano.",
  manual_sequence: "La definición de la secuencia difiere; la del origen está en el comentario. Hay que cambiarla a mano.",
};

/** «Crear columna orders.total» */
export function describeChange(c: SchemaChange): string {
  const name = c.table && c.table !== c.object ? `${c.table}.${c.object}` : c.object;
  const kind = t(KIND[c.kind] ?? c.kind);
  // un objeto cuya definición cambió se borra y se vuelve a crear: son dos cambios que van juntos
  if (c.detail === "replace" && c.action === "drop") return `${t("Quitar la versión antigua de")} ${kind} ${name}`;
  if (c.detail === "replace" && c.action === "create") return `${t("Crear la versión nueva de")} ${kind} ${name}`;
  return `${t(ACTION[c.action] ?? c.action)} ${kind} ${name}`;
}

export function warningText(code: string | null): string | null {
  return code ? t(WARNING[code] ?? code) : null;
}

/** Cambios que se marcan de entrada: todos menos los que borran. */
export function defaultSelection(changes: SchemaChange[]): Set<string> {
  return new Set(changes.filter((c) => !c.destructive).map((c) => c.id));
}

export interface ScriptOptions {
  targetSchema: string;
  sourceLabel: string;
  targetLabel: string;
}

/** Script con los cambios marcados, en el orden en que deben ejecutarse, dentro de una transacción. */
export function buildScript(changes: SchemaChange[], selected: Set<string>, opts: ScriptOptions): string {
  const picked = changes.filter((c) => selected.has(c.id)).sort((a, b) => a.order - b.order);
  if (picked.length === 0) return "";
  const lines: string[] = [
    `-- ${t("Script para igualar el destino con el origen")}`,
    `-- ${t("Origen")}: ${opts.sourceLabel}`,
    `-- ${t("Destino")}: ${opts.targetLabel}`,
    `-- ${t("Revísalo antes de ejecutarlo: lo marcado como destructivo borra datos o definiciones.")}`,
    "",
    `SET search_path TO "${opts.targetSchema.replace(/"/g, '""')}";`,
    "SET check_function_bodies = false;",
    "",
    "BEGIN;",
    "",
  ];
  for (const c of picked) {
    lines.push(`-- ${describeChange(c)}${c.detail && c.detail !== "replace" ? ` (${c.detail})` : ""}`);
    if (c.destructive) lines.push(`-- ${t("Destructivo")}`);
    const w = warningText(c.warning);
    if (w) lines.push(`-- ${t("Atención")}: ${w}`);
    lines.push(...c.statements, "");
  }
  lines.push("COMMIT;", "");
  return lines.join("\n");
}

export interface Group {
  key: string;
  title: string;
  changes: SchemaChange[];
}

const GROUP_TITLE: Record<string, string> = {
  view: "Vistas",
  function: "Funciones",
  type: "Tipos",
  sequence: "Secuencias",
};
const GROUP_ORDER = ["view", "function", "type", "sequence"];

/** Agrupa los cambios por tabla y, el resto, por clase de objeto. Las tablas van primero, por nombre. */
export function groupChanges(changes: SchemaChange[]): Group[] {
  const tables = new Map<string, SchemaChange[]>();
  const others = new Map<string, SchemaChange[]>();
  for (const c of changes) {
    if (c.table) {
      if (!tables.has(c.table)) tables.set(c.table, []);
      tables.get(c.table)!.push(c);
    } else {
      if (!others.has(c.kind)) others.set(c.kind, []);
      others.get(c.kind)!.push(c);
    }
  }
  const groups: Group[] = [...tables.entries()]
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([name, list]) => ({ key: `table:${name}`, title: name, changes: list.sort((a, b) => a.order - b.order) }));
  const kinds = [...others.keys()].sort((a, b) => {
    const ia = GROUP_ORDER.indexOf(a);
    const ib = GROUP_ORDER.indexOf(b);
    return (ia < 0 ? 99 : ia) - (ib < 0 ? 99 : ib);
  });
  for (const kind of kinds) {
    groups.push({ key: `kind:${kind}`, title: t(GROUP_TITLE[kind] ?? kind), changes: others.get(kind)!.sort((a, b) => a.order - b.order) });
  }
  return groups;
}

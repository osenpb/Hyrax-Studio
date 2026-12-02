import type { ColumnFilter, SortKey } from "./api";
import { parseFilter } from "./filters";

type Cell = string | null;

/** Clave de cada columna para ordenar y filtrar: el nombre, o nombre y posición si se repite (`a.id, b.id`). */
export function columnKeys(columns: string[]): string[] {
  return columns.map((name, i) => (columns.indexOf(name) === i ? name : `${name}#${i}`));
}

/** Lo que hace un clic en la cabecera: ascendente, descendente y sin orden; con Mayús, se suma a los demás. */
export function nextSorts(prev: SortKey[], column: string, additive: boolean): SortKey[] {
  const index = prev.findIndex((s) => s.column === column);
  if (additive) {
    if (index === -1) return [...prev, { column, descending: false }];
    if (!prev[index].descending) return prev.map((s, i) => (i === index ? { ...s, descending: true } : s));
    return prev.filter((_, i) => i !== index);
  }
  if (index !== -1 && prev.length === 1) {
    return prev[0].descending ? [] : [{ column, descending: true }];
  }
  return [{ column, descending: false }];
}

const INTEGER = /^-?\d+$/;
const NUMBER = /^-?\d+(\.\d+)?([eE][+-]?\d+)?$/;

export function compareValues(a: string, b: string): number {
  // Los enteros largos (bigint) no caben en un número de JavaScript.
  if (INTEGER.test(a) && INTEGER.test(b)) {
    const x = BigInt(a);
    const y = BigInt(b);
    return x < y ? -1 : x > y ? 1 : 0;
  }
  if (NUMBER.test(a) && NUMBER.test(b)) return Number(a) - Number(b);
  return a.localeCompare(b);
}

function matches(value: Cell, filter: ColumnFilter): boolean {
  if (filter.op === "is_null") return value === null;
  if (filter.op === "not_null") return value !== null;
  // Como en SQL: comparar con NULL no da verdadero.
  if (value === null) return false;
  const wanted = filter.value ?? "";
  switch (filter.op) {
    case "contains":
      return value.toLowerCase().includes(wanted.toLowerCase());
    case "starts_with":
      return value.toLowerCase().startsWith(wanted.toLowerCase());
    case "equals":
      return compareValues(value, wanted) === 0;
    case "not_equals":
      return compareValues(value, wanted) !== 0;
    case "gt":
      return compareValues(value, wanted) > 0;
    case "gte":
      return compareValues(value, wanted) >= 0;
    case "lt":
      return compareValues(value, wanted) < 0;
    case "lte":
      return compareValues(value, wanted) <= 0;
    default:
      return true;
  }
}

/**
 * Filtra y ordena en memoria las filas ya cargadas de un resultado, con la misma sintaxis que los filtros de las
 * tablas. Los NULL van al final al ordenar de menor a mayor y al principio al revés, como en PostgreSQL.
 */
export function localRows(columns: string[], rows: Cell[][], filters: Record<string, string>, sorts: SortKey[]): Cell[][] {
  const keys = columnKeys(columns);
  const wanted = keys
    .map((key, index) => ({ index, filter: parseFilter(key, filters[key] ?? "") }))
    .filter((f): f is { index: number; filter: ColumnFilter } => f.filter !== null);
  const order = sorts
    .map((s) => ({ index: keys.indexOf(s.column), sign: s.descending ? -1 : 1 }))
    .filter((s) => s.index >= 0);
  if (wanted.length === 0 && order.length === 0) return rows;
  const kept = wanted.length === 0 ? [...rows] : rows.filter((r) => wanted.every((f) => matches(r[f.index], f.filter)));
  if (order.length === 0) return kept;
  return kept.sort((a, b) => {
    for (const { index, sign } of order) {
      const x = a[index];
      const y = b[index];
      if (x === y) continue;
      const found = x === null ? 1 : y === null ? -1 : compareValues(x, y);
      if (found !== 0) return found * sign;
    }
    return 0;
  });
}

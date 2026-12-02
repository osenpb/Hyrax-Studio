// Lo que hace falta para dibujar barras o una línea a partir de las filas ya cargadas de un resultado.
import type { ResultSet } from "./api";

export type ChartKind = "bar" | "line";

export interface ChartPoint {
  label: string;
  /** `null`: sin valor (NULL en la fila). */
  value: number | null;
  /** El texto tal como llegó, para no perder cifras en el detalle. */
  raw: string | null;
}

/** Más marcas que estas no se leen. */
export const MAX_POINTS: Record<ChartKind, number> = { bar: 50, line: 500 };

const NUMBER = /^-?(\d+(\.\d*)?|\.\d+)([eE][+-]?\d+)?$/;
const toNumber = (v: string) => (NUMBER.test(v) && Number.isFinite(Number(v)) ? Number(v) : null);

/** Las columnas cuyos valores son todos números (y hay alguno). */
export function numericColumns(result: ResultSet): number[] {
  return result.columns.flatMap((_, c) => {
    let seen = false;
    for (const row of result.rows) {
      const v = row[c];
      if (v === null) continue;
      if (toNumber(v) === null) return [];
      seen = true;
    }
    return seen ? [c] : [];
  });
}

/** La primera columna que no sea la de valores, preferiblemente de texto, sirve de etiqueta. */
export function defaultColumns(result: ResultSet): { x: number; y: number } | null {
  const numeric = numericColumns(result);
  if (numeric.length === 0 || result.rows.length === 0) return null;
  const text = result.columns.findIndex((_, c) => !numeric.includes(c));
  const x = text >= 0 ? text : 0;
  // La última columna numérica suele ser la medida (las primeras suelen ser identificadores).
  const y = [...numeric].reverse().find((c) => c !== x) ?? numeric[0];
  return { x, y };
}

export function chartPoints(result: ResultSet, x: number, y: number, kind: ChartKind): { points: ChartPoint[]; left: number } {
  const points = result.rows.slice(0, MAX_POINTS[kind]).map((row) => {
    const raw = row[y];
    return { label: row[x] ?? "NULL", value: raw === null ? null : toNumber(raw), raw };
  });
  return { points, left: result.rows.length - points.length };
}

/** Marcas «redondas» del eje que cubren de `min` a `max`. */
export function niceTicks(min: number, max: number, count = 4): number[] {
  if (min === max) {
    if (min === 0) return [0, 1];
    return niceTicks(Math.min(min, 0), Math.max(max, 0), count);
  }
  const rough = (max - min) / count;
  const power = 10 ** Math.floor(Math.log10(rough));
  const step = [1, 2, 2.5, 5, 10].map((m) => m * power).find((s) => s >= rough)!;
  const first = Math.floor(min / step);
  const last = Math.ceil(max / step);
  // Multiplicar enteros por el paso evita arrastrar errores de suma; se redondea el ruido que quede.
  return Array.from({ length: last - first + 1 }, (_, i) => Number(((first + i) * step).toPrecision(12)));
}

export function formatTick(value: number): string {
  const abs = Math.abs(value);
  if (abs >= 1e9) return `${Number((value / 1e9).toPrecision(3))}B`;
  if (abs >= 1e6) return `${Number((value / 1e6).toPrecision(3))}M`;
  if (abs >= 1e4) return `${Number((value / 1e3).toPrecision(3))}k`;
  return String(Number(value.toPrecision(6)));
}

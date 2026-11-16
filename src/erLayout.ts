// Disposición automática del diagrama entidad-relación, en capas: las tablas a las que apuntan las claves foráneas
// quedan a la izquierda y las que apuntan a ellas a la derecha. Dentro de cada capa se ordena por la posición media
// de las vecinas para cruzar pocas líneas. Las tablas sin relaciones van en una cuadrícula debajo.

import type { ErColumn, ErRelation, ErTable } from "./api";

export const NODE_WIDTH = 230;
export const HEADER_HEIGHT = 30;
export const ROW_HEIGHT = 20;
const FOOT_HEIGHT = 18;
const GAP_X = 110;
const GAP_Y = 36;
/** Columnas que se muestran como máximo con «todas las columnas». */
export const MAX_SHOWN = 30;

export const tableKey = (schema: string, name: string) => `${schema}.${name}`;

export interface Visible {
  columns: ErColumn[];
  hidden: number;
}

/** Columnas que se dibujan: solo las claves (o las primeras 3 si no hay) o todas hasta el máximo. */
export function visibleColumns(table: ErTable, showAll: boolean): Visible {
  let columns: ErColumn[];
  if (showAll) {
    columns = table.columns.slice(0, MAX_SHOWN);
  } else {
    columns = table.columns.filter((c) => c.primaryKey || c.foreignKey);
    if (columns.length === 0) columns = table.columns.slice(0, 3);
  }
  return { columns, hidden: table.columns.length - columns.length };
}

export function nodeHeight(table: ErTable, showAll: boolean): number {
  const v = visibleColumns(table, showAll);
  return HEADER_HEIGHT + v.columns.length * ROW_HEIGHT + (v.hidden > 0 ? FOOT_HEIGHT : 0) + 6;
}

export interface Placed {
  key: string;
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface Layout {
  nodes: Map<string, Placed>;
  width: number;
  height: number;
}

interface Item {
  key: string;
  w: number;
  h: number;
}

/** Capa de cada tabla: una tabla va una capa a la derecha de todas las que referencia. Los ciclos se cortan. */
export function assignLayers(keys: string[], edges: { from: string; to: string }[]): Map<string, number> {
  const parents = new Map<string, string[]>();
  for (const k of keys) parents.set(k, []);
  for (const e of edges) {
    if (e.from !== e.to && parents.has(e.from) && parents.has(e.to)) parents.get(e.from)!.push(e.to);
  }
  const layer = new Map<string, number>();
  const visiting = new Set<string>();
  const visit = (k: string): number => {
    const known = layer.get(k);
    if (known !== undefined) return known;
    if (visiting.has(k)) return 0; // ciclo: se corta aquí
    visiting.add(k);
    let l = 0;
    for (const p of parents.get(k) ?? []) l = Math.max(l, visit(p) + 1);
    visiting.delete(k);
    layer.set(k, l);
    return l;
  };
  keys.forEach(visit);
  return layer;
}

export function layoutDiagram(items: Item[], relations: { from: string; to: string }[]): Layout {
  const byKey = new Map(items.map((i) => [i.key, i]));
  const edges = relations.filter((r) => r.from !== r.to && byKey.has(r.from) && byKey.has(r.to));
  const connected = new Set<string>();
  edges.forEach((e) => {
    connected.add(e.from);
    connected.add(e.to);
  });
  const linked = items.filter((i) => connected.has(i.key)).map((i) => i.key);
  const isolated = items.filter((i) => !connected.has(i.key));

  const layers = assignLayers(linked, edges);
  const depth = Math.max(-1, ...layers.values());
  const columns: string[][] = Array.from({ length: depth + 1 }, () => []);
  for (const k of linked) columns[layers.get(k)!].push(k);
  columns.forEach((c) => c.sort());

  const neighbours = (k: string, other: number): string[] => {
    const out: string[] = [];
    for (const e of edges) {
      if (e.from === k && layers.get(e.to) === other) out.push(e.to);
      if (e.to === k && layers.get(e.from) === other) out.push(e.from);
    }
    return out;
  };
  const reorder = (col: string[], toward: number) => {
    const index = new Map(columns[toward].map((k, i) => [k, i]));
    const score = new Map<string, number>();
    col.forEach((k, i) => {
      const ns = neighbours(k, toward).map((n) => index.get(n)!).filter((n) => n !== undefined);
      score.set(k, ns.length ? ns.reduce((a, b) => a + b, 0) / ns.length : i);
    });
    col.sort((a, b) => score.get(a)! - score.get(b)! || a.localeCompare(b));
  };
  for (let pass = 0; pass < 4; pass++) {
    for (let l = 1; l < columns.length; l++) reorder(columns[l], l - 1);
    for (let l = columns.length - 2; l >= 0; l--) reorder(columns[l], l + 1);
  }

  const colWidth = Math.max(0, ...linked.map((k) => byKey.get(k)!.w));
  const heights = columns.map((c) => c.reduce((sum, k) => sum + byKey.get(k)!.h + GAP_Y, -GAP_Y));
  const tallest = Math.max(0, ...heights);
  const nodes = new Map<string, Placed>();
  columns.forEach((col, l) => {
    let y = (tallest - heights[l]) / 2;
    for (const k of col) {
      const it = byKey.get(k)!;
      nodes.set(k, { key: k, x: l * (colWidth + GAP_X), y, w: it.w, h: it.h });
      y += it.h + GAP_Y;
    }
  });

  const layeredWidth = columns.length ? columns.length * colWidth + (columns.length - 1) * GAP_X : 0;
  let width = layeredWidth;
  let height = tallest;
  if (isolated.length) {
    const cell = Math.max(...isolated.map((i) => i.w)) + 40;
    const perRow = Math.max(1, Math.min(6, Math.floor(Math.max(layeredWidth, cell * 3) / cell)));
    const top = linked.length ? tallest + 70 : 0;
    const rowHeights: number[] = [];
    isolated.forEach((it, i) => {
      const r = Math.floor(i / perRow);
      rowHeights[r] = Math.max(rowHeights[r] ?? 0, it.h);
    });
    const rowTop = rowHeights.map((_, r) => top + rowHeights.slice(0, r).reduce((a, h) => a + h + GAP_Y, 0));
    isolated.forEach((it, i) => {
      const r = Math.floor(i / perRow);
      nodes.set(it.key, { key: it.key, x: (i % perRow) * cell, y: rowTop[r], w: it.w, h: it.h });
    });
    width = Math.max(width, perRow * cell - 40);
    height = rowTop[rowTop.length - 1] + rowHeights[rowHeights.length - 1];
  }
  return { nodes, width, height };
}

export interface Anchor {
  x: number;
  y: number;
  /** Lado del que sale la línea: -1 izquierda, 1 derecha. */
  side: -1 | 1;
}

/** Fila (índice entre las columnas dibujadas) donde se ancla una relación; si la columna no se ve, la cabecera. */
export function anchorRow(table: ErTable, showAll: boolean, columns: string[]): number {
  const visible = visibleColumns(table, showAll).columns;
  for (const c of columns) {
    const i = visible.findIndex((v) => v.name === c);
    if (i >= 0) return i;
  }
  return -1;
}

export function anchorY(node: Placed, row: number): number {
  return row < 0 ? node.y + HEADER_HEIGHT / 2 : node.y + HEADER_HEIGHT + row * ROW_HEIGHT + ROW_HEIGHT / 2;
}

/** Extremos de la línea de una relación: se conectan los lados enfrentados de las dos tablas. */
export function relationEnds(
  from: Placed,
  fromRow: number,
  to: Placed,
  toRow: number,
): { a: Anchor; b: Anchor } {
  const fromCentre = from.x + from.w / 2;
  const toCentre = to.x + to.w / 2;
  if (Math.abs(fromCentre - toCentre) < 1) {
    // misma columna: las dos salen por la derecha y se curvan hacia fuera
    return {
      a: { x: from.x + from.w, y: anchorY(from, fromRow), side: 1 },
      b: { x: to.x + to.w, y: anchorY(to, toRow), side: 1 },
    };
  }
  const fromIsRight = fromCentre > toCentre;
  return {
    a: { x: fromIsRight ? from.x : from.x + from.w, y: anchorY(from, fromRow), side: fromIsRight ? -1 : 1 },
    b: { x: fromIsRight ? to.x + to.w : to.x, y: anchorY(to, toRow), side: fromIsRight ? 1 : -1 },
  };
}

export function relationPath(a: Anchor, b: Anchor): string {
  const dx = Math.max(40, Math.abs(b.x - a.x) / 2);
  return `M ${a.x} ${a.y} C ${a.x + a.side * dx} ${a.y}, ${b.x + b.side * dx} ${b.y}, ${b.x} ${b.y}`;
}

export function relationKeys(r: ErRelation): { from: string; to: string } {
  return { from: tableKey(r.fromSchema, r.fromTable), to: tableKey(r.toSchema, r.toTable) };
}

/** Diagrama como texto `erDiagram` de Mermaid, para pegarlo en documentación. */
export function toMermaid(tables: ErTable[], relations: ErRelation[]): string {
  const id = (t: { schema: string; name: string } | { schema: string; table: string }) =>
    ("name" in t ? `${t.schema}_${t.name}` : `${t.schema}_${t.table}`).replace(/[^A-Za-z0-9_]/g, "_");
  const lines = ["erDiagram"];
  for (const r of relations) {
    const left = r.optional ? "|o" : "||";
    const right = r.oneToOne ? "o|" : "o{";
    // «padre ||--o{ hijo»: el padre es la tabla referenciada; con clave opcional el hijo puede no tener padre
    lines.push(
      `    ${id({ schema: r.toSchema, table: r.toTable })} ${left}--${right} ${id({ schema: r.fromSchema, table: r.fromTable })} : "${r.name}"`,
    );
  }
  for (const t of tables) {
    lines.push(`    ${id(t)} {`);
    for (const c of t.columns) {
      const type = c.dataType.replace(/[^A-Za-z0-9_]/g, "_").replace(/_+$/g, "") || "type";
      lines.push(`        ${type} ${c.name.replace(/[^A-Za-z0-9_]/g, "_")}${c.primaryKey ? " PK" : c.foreignKey ? " FK" : ""}`);
    }
    lines.push("    }");
  }
  return lines.join("\n") + "\n";
}

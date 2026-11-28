// Dominios del diagrama: agrupan las tablas en recuadros con nombre, para ver el esquema por áreas (usuarios, pedidos,
// facturación…) en lugar de una sola nube. Hay dos criterios: el prefijo del nombre y las relaciones entre tablas.

import type { ErRelation, ErTable } from "./api";
import { relationKeys, tableKey } from "./erLayout";

export type Grouping = "none" | "prefix" | "relations";

/** Grupo de las tablas sueltas que no encajan en ningún dominio y de las muy referenciadas (el «núcleo»). */
export const OTHER_GROUP = "~other";
export const CORE_GROUP = "~core";

export interface Domains {
  /** Clave de tabla → id de grupo. */
  of: Map<string, string>;
  /** Id de grupo → nombre a mostrar (los ids especiales no tienen: los nombra quien dibuja). */
  labels: Map<string, string>;
}

/** Raíz del nombre sin plural, para que `articulo` y `articulos` caigan en el mismo dominio. */
export function stem(word: string): string {
  const w = word.toLowerCase();
  if (w.length > 4 && w.endsWith("ies")) return w.slice(0, -3) + "y";
  if (w.length > 4 && /(ses|xes|zes|ches|shes)$/.test(w)) return w.slice(0, -2);
  if (w.length > 3 && w.endsWith("s") && !w.endsWith("ss")) return w.slice(0, -1);
  return w;
}

/** Primer trozo del nombre separado por `_`, `-` o `.`; sin separador no hay prefijo. */
function prefixOf(name: string): string | null {
  const m = /^([^_\-.]+)[_\-.]/.exec(name);
  return m && m[1].length >= 2 ? m[1] : null;
}

/** Por prefijo del nombre: `user_roles` y `user_sessions` forman «user». Un dominio necesita al menos dos tablas. */
export function groupByPrefix(tables: ErTable[]): Domains {
  const byStem = new Map<string, string[]>();
  const shown = new Map<string, string>();
  const keyOf = new Map<string, string>(); // clave de tabla → raíz
  for (const t of tables) {
    const k = tableKey(t.schema, t.name);
    const prefix = prefixOf(t.name);
    if (prefix) {
      const s = stem(prefix);
      keyOf.set(k, s);
      if (!shown.has(s) || prefix.length < shown.get(s)!.length) shown.set(s, prefix);
    }
  }
  // una tabla sin prefijo cuyo nombre coincide con un dominio (`articulos` con `articulo_*`) se une a él
  for (const t of tables) {
    const k = tableKey(t.schema, t.name);
    if (!keyOf.has(k)) {
      const s = stem(t.name);
      if (shown.has(s)) keyOf.set(k, s);
    }
  }
  for (const t of tables) {
    const k = tableKey(t.schema, t.name);
    const s = keyOf.get(k);
    if (s) byStem.set(s, [...(byStem.get(s) ?? []), k]);
  }
  const of = new Map<string, string>();
  const labels = new Map<string, string>();
  for (const [s, keys] of byStem) {
    if (keys.length < 2) continue;
    const id = `p:${s}`;
    labels.set(id, shown.get(s) ?? s);
    keys.forEach((k) => of.set(k, id));
  }
  for (const t of tables) {
    const k = tableKey(t.schema, t.name);
    if (!of.has(k)) of.set(k, OTHER_GROUP);
  }
  return { of, labels };
}

/**
 * Por relaciones: se buscan comunidades (conjuntos de tablas muy conectadas entre sí) con propagación de etiquetas.
 * Las tablas a las que apunta media base (usuarios, países…) unirían todo en una sola nube, así que van aparte, en el
 * «núcleo». Cada dominio se llama como su tabla más referenciada.
 */
export function groupByRelations(tables: ErTable[], relations: ErRelation[]): Domains {
  const keys = tables.map((t) => tableKey(t.schema, t.name)).sort();
  const known = new Set(keys);
  const names = new Map(tables.map((t) => [tableKey(t.schema, t.name), t.name]));
  const weight = new Map<string, Map<string, number>>(keys.map((k) => [k, new Map()]));
  const edges: [string, string][] = [];
  for (const r of relations) {
    const { from, to } = relationKeys(r);
    if (from === to || !known.has(from) || !known.has(to)) continue;
    weight.get(from)!.set(to, (weight.get(from)!.get(to) ?? 0) + 1);
    weight.get(to)!.set(from, (weight.get(to)!.get(from) ?? 0) + 1);
    edges.push([from, to]);
  }
  const limit = Math.max(6, Math.ceil(keys.length * 0.25));
  const hubs = new Set(keys.filter((k) => weight.get(k)!.size >= limit));

  const label = new Map<string, string>(keys.filter((k) => !hubs.has(k)).map((k) => [k, k]));
  for (let round = 0; round < 30; round++) {
    let changed = false;
    for (const k of label.keys()) {
      const score = new Map<string, number>();
      for (const [n, w] of weight.get(k)!) {
        if (hubs.has(n)) continue;
        const l = label.get(n)!;
        score.set(l, (score.get(l) ?? 0) + w);
      }
      if (score.size === 0) continue;
      const top = Math.max(...score.values());
      const best = [...score].filter(([, v]) => v === top).map(([l]) => l).sort();
      if (best.includes(label.get(k)!)) continue;
      label.set(k, best[0]);
      changed = true;
    }
    if (!changed) break;
  }

  const members = new Map<string, string[]>();
  for (const [k, l] of label) members.set(l, [...(members.get(l) ?? []), k]);
  const of = new Map<string, string>();
  const labels = new Map<string, string>();
  for (const [l, list] of members) {
    if (list.length < 2) continue;
    // la tabla más referenciada por las demás del propio dominio le da nombre
    const inbound = new Map<string, number>();
    const inside = new Set(list);
    for (const [from, to] of edges) if (inside.has(from) && inside.has(to)) inbound.set(to, (inbound.get(to) ?? 0) + 1);
    const head = [...list].sort(
      (a, b) =>
        (inbound.get(b) ?? 0) - (inbound.get(a) ?? 0) || names.get(a)!.length - names.get(b)!.length || a.localeCompare(b),
    )[0];
    const id = `r:${l}`;
    labels.set(id, names.get(head)!);
    list.forEach((k) => of.set(k, id));
  }
  for (const k of keys) {
    if (of.has(k)) continue;
    of.set(k, hubs.has(k) ? CORE_GROUP : OTHER_GROUP);
  }
  return { of, labels };
}

export function groupTables(mode: Grouping, tables: ErTable[], relations: ErRelation[]): Domains | null {
  if (mode === "prefix") return groupByPrefix(tables);
  if (mode === "relations") return groupByRelations(tables, relations);
  return null;
}

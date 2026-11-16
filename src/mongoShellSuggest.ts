// Autocompletado del shell de MongoDB: colecciones, bases y métodos de lectura que el shell admite.

import type { SuggestResult, Suggestion } from "./mongoSuggest";
import { t } from "./i18n";

export interface ShellContext {
  collections: string[];
  databases: string[];
}

const DB_METHODS: Suggestion[] = [
  { label: "getCollection(", insert: 'getCollection("', detail: "colección por nombre" },
  { label: "getCollectionNames()", insert: "getCollectionNames()", detail: "lista las colecciones" },
  { label: "getName()", insert: "getName()", detail: "base actual" },
];

const COLLECTION_METHODS: Suggestion[] = [
  { label: "find(", insert: "find(", detail: "find(filtro, proyección)" },
  { label: "findOne(", insert: "findOne(", detail: "un documento" },
  { label: "aggregate(", insert: "aggregate([", detail: "pipeline de etapas" },
  { label: "countDocuments(", insert: "countDocuments(", detail: "conteo exacto" },
  { label: "estimatedDocumentCount()", insert: "estimatedDocumentCount()", detail: "conteo estimado" },
  { label: "distinct(", insert: 'distinct("', detail: "valores distintos de un campo" },
];

const CURSOR_METHODS: Suggestion[] = [
  { label: "sort(", insert: "sort({ ", detail: "orden: 1 o -1" },
  { label: "limit(", insert: "limit(", detail: "máximo 200" },
  { label: "skip(", insert: "skip(", detail: "saltar documentos" },
  { label: "count()", insert: "count()", detail: "contar los que coinciden" },
  { label: "toArray()", insert: "toArray()" },
];

function pick(candidates: Suggestion[], partial: string): Suggestion[] {
  const p = partial.toLowerCase();
  return candidates
    .filter((c) => c.label.toLowerCase().startsWith(p) && c.label.toLowerCase() !== p)
    .map((c) => (c.detail ? { ...c, detail: t(c.detail) } : c));
}

export function suggestShell(text: string, caret: number, ctx: ShellContext, force = false): SuggestResult | null {
  const before = text.slice(0, caret);
  // el tramo que se reemplaza llega hasta el final de la palabra bajo el cursor
  const tail = /^[\w$]*/.exec(text.slice(caret))?.[0] ?? "";
  const result = (items: Suggestion[], partial: string): SuggestResult | null =>
    items.length ? { items, from: caret - partial.length, to: caret + tail.length } : null;

  let m = /^\s*show\s+(\w*)$/.exec(before);
  if (m) {
    return result(
      pick([{ label: "dbs", insert: "dbs" }, { label: "collections", insert: "collections" }], m[1]),
      m[1],
    );
  }
  m = /^\s*use\s+(\S*)$/.exec(before);
  if (m) {
    return result(
      pick(ctx.databases.map((d) => ({ label: d, insert: d })), m[1]).slice(0, 30),
      m[1],
    );
  }
  // db.<colección o método de db>
  m = /^\s*db\.([\w$]*)$/.exec(before);
  if (m) {
    if (m[1] === "" && !force && !before.endsWith(".")) return null;
    const cols = ctx.collections.filter((c) => /^[A-Za-z_][\w]*$/.test(c)).map((c) => ({ label: c, insert: c, detail: "colección" }));
    return result(pick([...cols, ...DB_METHODS], m[1]).slice(0, 40), m[1]);
  }
  // db.<colección>.<método>
  m = /^\s*db(?:\.[A-Za-z_][\w$]*|\.getCollection\("[^"]*"\)|\["[^"]*"\])\.([\w$]*)$/.exec(before);
  if (m) return result(pick(COLLECTION_METHODS, m[1]), m[1]);
  // db.<colección>.find(...).<método del cursor>
  m = /^\s*db\S*\.find\(.*\)\.([\w$]*)$/.exec(before);
  if (m) return result(pick(CURSOR_METHODS, m[1]), m[1]);
  // nombre de colección dentro de db.getCollection("…
  m = /^\s*db\.getCollection\("([^"]*)$/.exec(before);
  if (m) return result(pick(ctx.collections.map((c) => ({ label: c, insert: c })), m[1]).slice(0, 40), m[1]);
  return null;
}

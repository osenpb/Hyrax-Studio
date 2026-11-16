// Esquema inferido por muestreo: qué campos tienen los documentos, de qué tipos y con qué frecuencia.
// MongoDB no tiene esquema fijo; esto describe lo que realmente hay en una muestra aleatoria.

import { describe, type BsonKind } from "./ejson";

type Doc = Record<string, unknown>;

export interface SchemaType {
  kind: BsonKind;
  /** Veces que el campo tuvo este tipo. */
  count: number;
  /** Porcentaje entre las veces que el campo apareció con valor. */
  percent: number;
}

export interface SchemaField {
  /** Ruta con puntos; `[]` marca los elementos de un arreglo (`items[].sku`). */
  path: string;
  depth: number;
  /** Documentos de la muestra donde el campo aparece al menos una vez. */
  documents: number;
  /** Porcentaje de documentos de la muestra donde aparece. */
  presence: number;
  types: SchemaType[];
}

/** Profundidad máxima que se recorre (evita explorar documentos absurdamente anidados). */
const MAX_DEPTH = 8;
const MAX_FIELDS = 500;

interface Acc {
  docs: Set<number>;
  types: Map<BsonKind, number>;
}

export function inferSchema(docs: Doc[]): { fields: SchemaField[]; truncated: boolean } {
  const fields = new Map<string, Acc>();
  let truncated = false;

  const record = (path: string, value: unknown, docIndex: number) => {
    let acc = fields.get(path);
    if (!acc) {
      if (fields.size >= MAX_FIELDS) {
        truncated = true;
        return;
      }
      acc = { docs: new Set(), types: new Map() };
      fields.set(path, acc);
    }
    acc.docs.add(docIndex);
    const kind = describe(value).kind;
    acc.types.set(kind, (acc.types.get(kind) ?? 0) + 1);
  };

  const walk = (value: unknown, path: string, depth: number, docIndex: number) => {
    record(path, value, docIndex);
    if (depth >= MAX_DEPTH) return;
    const kind = describe(value).kind;
    if (kind === "Object") {
      for (const [key, v] of Object.entries(value as Doc)) walk(v, `${path}.${key}`, depth + 1, docIndex);
    } else if (kind === "Array") {
      for (const item of value as unknown[]) walk(item, `${path}[]`, depth + 1, docIndex);
    }
  };

  docs.forEach((doc, i) => {
    for (const [key, v] of Object.entries(doc)) walk(v, key, 0, i);
  });

  const total = docs.length || 1;
  const out: SchemaField[] = [...fields.entries()].map(([path, acc]) => {
    const occurrences = [...acc.types.values()].reduce((a, b) => a + b, 0);
    return {
      path,
      depth: path.split(/\.|\[\]/).filter(Boolean).length - 1,
      documents: acc.docs.size,
      presence: (acc.docs.size / total) * 100,
      types: [...acc.types.entries()]
        .map(([kind, n]) => ({ kind, count: n, percent: (n / occurrences) * 100 }))
        .sort((a, b) => b.count - a.count),
    };
  });
  // El orden de aparición (primer documento donde está cada campo) se conserva: `_id` primero y los
  // campos anidados justo debajo de su padre.
  return { fields: out, truncated };
}

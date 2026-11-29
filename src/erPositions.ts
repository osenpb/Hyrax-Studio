// Posiciones que el usuario movió a mano en un diagrama. Se guardan por conexión, esquema y tabla central, y solo
// valen mientras el diagrama conserve la misma forma (columnas visibles, sentido y dominios); si cambia, se descartan.

export type Moved = Record<string, { x: number; y: number }>;

const PREFIX = "hyrax-er:";
/** Diagramas recordados como máximo: los más antiguos se olvidan. */
export const MAX_REMEMBERED = 60;

export interface Shape {
  columns: string;
  vertical: boolean;
  grouping: string;
}

const shapeId = (s: Shape) => `${s.columns}|${s.vertical ? "v" : "h"}|${s.grouping}`;

export function positionsKey(connId: string, schema: string, table: string | undefined): string {
  return `${PREFIX}${connId}:${schema}:${table ?? "*"}`;
}

interface Stored {
  shape: string;
  at: number;
  moved: Moved;
}

function valid(m: unknown): m is Moved {
  if (!m || typeof m !== "object") return false;
  return Object.values(m as object).every(
    (p) => p && typeof p === "object" && Number.isFinite((p as { x: number }).x) && Number.isFinite((p as { y: number }).y),
  );
}

/** Posiciones guardadas, limitadas a las tablas que siguen en el diagrama. */
export function loadPositions(key: string, shape: Shape, keys: Set<string>): Moved {
  try {
    const raw = localStorage.getItem(key);
    if (!raw) return {};
    const stored = JSON.parse(raw) as Stored;
    if (stored.shape !== shapeId(shape) || !valid(stored.moved)) return {};
    return Object.fromEntries(Object.entries(stored.moved).filter(([k]) => keys.has(k)));
  } catch {
    return {};
  }
}

export function savePositions(key: string, shape: Shape, moved: Moved): void {
  try {
    if (Object.keys(moved).length === 0) {
      localStorage.removeItem(key);
      return;
    }
    const stored: Stored = { shape: shapeId(shape), at: Date.now(), moved };
    localStorage.setItem(key, JSON.stringify(stored));
    prune();
  } catch {
    // sin almacenamiento disponible: simplemente no se recuerdan
  }
}

function prune() {
  const found: { key: string; at: number }[] = [];
  for (let i = 0; i < localStorage.length; i++) {
    const key = localStorage.key(i);
    if (!key?.startsWith(PREFIX)) continue;
    try {
      found.push({ key, at: (JSON.parse(localStorage.getItem(key) ?? "{}") as Stored).at ?? 0 });
    } catch {
      found.push({ key, at: 0 });
    }
  }
  found.sort((a, b) => b.at - a.at);
  found.slice(MAX_REMEMBERED).forEach((f) => localStorage.removeItem(f.key));
}

/** Olvida todas las posiciones de una conexión (al borrar sus datos guardados). */
export function clearPositionsOf(connIdPrefix: string): void {
  const doomed: string[] = [];
  for (let i = 0; i < localStorage.length; i++) {
    const key = localStorage.key(i);
    if (key?.startsWith(PREFIX + connIdPrefix)) doomed.push(key);
  }
  doomed.forEach((k) => localStorage.removeItem(k));
}

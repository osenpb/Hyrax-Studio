// Tablas y vistas favoritas y recientes de la barra lateral. Solo se guardan nombres (conexión, base, schema y tabla),
// nunca datos ni credenciales.
import { profileOfSession, type RelationKind } from "./api";

export interface QuickItem {
  session: string;
  schema: string;
  table: string;
  kind: RelationKind;
}

export interface QuickAccess {
  favorites: QuickItem[];
  recents: QuickItem[];
}

const KEY = "hyrax-quick-access";
export const MAX_RECENTS = 8;
const MAX_FAVORITES = 100;
const KINDS: RelationKind[] = ["table", "view", "matview", "foreign"];

export const sameItem = (a: QuickItem, b: QuickItem) => a.session === b.session && a.schema === b.schema && a.table === b.table;

const isItem = (v: unknown): v is QuickItem => {
  const i = v as QuickItem | null;
  return !!i && typeof i.session === "string" && typeof i.schema === "string" && typeof i.table === "string" && KINDS.includes(i.kind);
};

export function loadQuickAccess(): QuickAccess {
  try {
    const raw = JSON.parse(localStorage.getItem(KEY) ?? "null");
    const list = (v: unknown, max: number) => (Array.isArray(v) ? v.filter(isItem).slice(0, max) : []);
    return { favorites: list(raw?.favorites, MAX_FAVORITES), recents: list(raw?.recents, MAX_RECENTS) };
  } catch {
    return { favorites: [], recents: [] };
  }
}

export function saveQuickAccess(value: QuickAccess) {
  try {
    localStorage.setItem(KEY, JSON.stringify(value));
  } catch {
    // Es una comodidad: si no se puede guardar, solo dura esta sesión.
  }
}

export const isFavorite = (q: QuickAccess, item: QuickItem) => q.favorites.some((f) => sameItem(f, item));

export const toggleFavorite = (q: QuickAccess, item: QuickItem): QuickAccess => ({
  ...q,
  favorites: isFavorite(q, item) ? q.favorites.filter((f) => !sameItem(f, item)) : [...q.favorites, item].slice(-MAX_FAVORITES),
});

export const addRecent = (q: QuickAccess, item: QuickItem): QuickAccess => ({
  ...q,
  recents: [item, ...q.recents.filter((r) => !sameItem(r, item))].slice(0, MAX_RECENTS),
});

/** Quita de las dos listas lo que cumpla `gone` (una conexión borrada, una base o una tabla eliminada). */
export function forget(q: QuickAccess, gone: (item: QuickItem) => boolean): QuickAccess {
  return { favorites: q.favorites.filter((i) => !gone(i)), recents: q.recents.filter((i) => !gone(i)) };
}

export const ofProfile = (profileId: string) => (item: QuickItem) => profileOfSession(item.session) === profileId;

// Plantillas propias del usuario para el editor SQL. Se expanden igual que las incluidas: se escribe la abreviatura y
// se pulsa Enter o Tab; dentro de la plantilla, `${nombre}` marca un campo a rellenar y Tab salta al siguiente.

import { snippetCompletion, type Completion } from "@codemirror/autocomplete";

export interface UserSnippet {
  abbr: string;
  description: string;
  template: string;
}

const KEY = "hyrax-snippets";
export const MAX_SNIPPETS = 200;
export const MAX_TEMPLATE = 20000;
const ABBR = /^[A-Za-z_][A-Za-z0-9_]{0,23}$/;

/** Motivo por el que una plantilla no vale, o null si es válida. */
export function snippetProblem(s: UserSnippet): "abbr" | "template" | null {
  if (!ABBR.test(s.abbr)) return "abbr";
  if (s.template.trim() === "" || s.template.length > MAX_TEMPLATE) return "template";
  return null;
}

function valid(v: unknown): v is UserSnippet {
  if (!v || typeof v !== "object") return false;
  const o = v as Record<string, unknown>;
  return (
    typeof o.abbr === "string" &&
    typeof o.template === "string" &&
    (o.description === undefined || typeof o.description === "string") &&
    snippetProblem({ abbr: o.abbr, description: "", template: o.template }) === null
  );
}

export function loadSnippets(): UserSnippet[] {
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(KEY) ?? "[]");
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter(valid)
      .slice(0, MAX_SNIPPETS)
      .map((s) => ({ abbr: s.abbr, description: s.description ?? "", template: s.template }));
  } catch {
    return [];
  }
}

export function saveSnippets(list: UserSnippet[]): void {
  try {
    localStorage.setItem(KEY, JSON.stringify(list.slice(0, MAX_SNIPPETS)));
  } catch {
    // sin almacenamiento disponible
  }
}

/** Añade o reemplaza (por abreviatura, sin distinguir mayúsculas) y devuelve la lista nueva. */
export function upsertSnippet(list: UserSnippet[], s: UserSnippet, replacing?: string): UserSnippet[] {
  const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();
  const rest = list.filter((x) => !same(x.abbr, s.abbr) && !(replacing !== undefined && same(x.abbr, replacing)));
  return [...rest, s].sort((a, b) => a.abbr.toLowerCase().localeCompare(b.abbr.toLowerCase())).slice(0, MAX_SNIPPETS);
}

export function removeSnippet(list: UserSnippet[], abbr: string): UserSnippet[] {
  return list.filter((x) => x.abbr !== abbr);
}

export function clearSnippets(): void {
  try {
    localStorage.removeItem(KEY);
  } catch {
    // nada que borrar
  }
}

/** Plantillas del usuario como sugerencias del editor, con más prioridad que las incluidas. */
export function userCompletions(): Completion[] {
  return loadSnippets().map((s) =>
    snippetCompletion(s.template, { label: s.abbr, detail: s.description || undefined, type: "text", boost: -1 }),
  );
}

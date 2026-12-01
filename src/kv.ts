import { t } from "./i18n";

/** «1 h 5 min» a partir de milisegundos; solo las dos unidades más grandes. */
export function formatDuration(ms: number): string {
  const total = Math.max(0, Math.round(ms / 1000));
  const days = Math.floor(total / 86400);
  const hours = Math.floor((total % 86400) / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  const parts: string[] = [];
  if (days) parts.push(`${days} d`);
  if (hours) parts.push(`${hours} h`);
  if (minutes && parts.length < 2) parts.push(`${minutes} min`);
  if (seconds && parts.length < 2 && !days) parts.push(`${seconds} s`);
  return parts.slice(0, 2).join(" ") || "0 s";
}

/** Texto de la caducidad de una clave (`null` = no caduca). */
export function formatTtl(ttlMs: number | null): string {
  return ttlMs === null ? t("Sin caducidad") : t("Caduca en {time}", { time: formatDuration(ttlMs) });
}

export function formatBytes(bytes: number | null): string | undefined {
  if (bytes === null || bytes < 0) return undefined;
  const units = ["B", "KB", "MB", "GB"];
  let n = bytes;
  let u = 0;
  while (n >= 1024 && u < units.length - 1) {
    n /= 1024;
    u++;
  }
  return `${n >= 10 || u === 0 ? Math.round(n) : n.toFixed(1)} ${units[u]}`;
}

/**
 * Líneas `campo=valor` (una por campo) de una entrada de stream. El primer `=` separa el campo del valor, así que el
 * valor puede llevar más `=`. Lanza Error con la línea que falla.
 */
export function parseFieldLines(text: string): [string, string][] {
  const fields: [string, string][] = [];
  text.split(/\r?\n/).forEach((line, i) => {
    if (!line.trim()) return;
    const eq = line.indexOf("=");
    if (eq <= 0) throw new Error(t("La línea {n} debe ser campo=valor.", { n: i + 1 }));
    fields.push([line.slice(0, eq), line.slice(eq + 1)]);
  });
  if (fields.length === 0) throw new Error(t("Escribe al menos un campo (campo=valor)."));
  return fields;
}

/** Segundos de un campo de caducidad: vacío = sin caducidad (`null`); si no, un entero positivo. */
export function parseSeconds(text: string): number | null {
  const value = text.trim();
  if (value === "") return null;
  if (!/^\d+$/.test(value) || Number(value) < 1) throw new Error(t("La caducidad son segundos enteros mayores que 0."));
  return Number(value);
}

/** Si el texto es JSON de un objeto o una lista, lo devuelve ya leído; si no, `null` (un número suelto no es «JSON» para el visor). */
export function parseJsonContainer(text: string): unknown | null {
  const trimmed = text.trim();
  if (!(trimmed.startsWith("{") || trimmed.startsWith("["))) return null;
  try {
    const value: unknown = JSON.parse(trimmed);
    return typeof value === "object" && value !== null ? value : null;
  } catch {
    return null;
  }
}

/** El JSON con sangría de dos espacios, para leerlo. */
export function prettyJson(value: unknown): string {
  return JSON.stringify(value, null, 2);
}

/** El JSON en una sola línea, tal como suele guardarse. */
export function compactJson(value: unknown): string {
  return JSON.stringify(value);
}

/** ¿Está en una sola línea? (para guardar de vuelta en el mismo formato en que estaba). */
export function isCompactJson(text: string): boolean {
  return !text.trim().includes("\n");
}

/** Lee el JSON de un cuadro de edición y lo escribe compacto o con sangría. Lanza Error si no es JSON de objeto o lista. */
export function formatJsonForSave(text: string, compact: boolean): string {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch (e) {
    throw new Error(t("El JSON no es válido: {error}", { error: e instanceof Error ? e.message : String(e) }));
  }
  if (typeof value !== "object" || value === null) throw new Error(t("Se esperaba un objeto o una lista JSON."));
  return compact ? compactJson(value) : prettyJson(value);
}

/** Hexadecimal con espacios (`DE AD BE EF`) en líneas de 16 bytes, para leerlo. */
/** Cada byte del valor en binario (el bit 0 de un bitmap de Redis es el más significativo del primer byte), 8 bytes por línea. */
export function bitLines(hex: string): string {
  const bytes = hex.trim().split(/\s+/).filter(Boolean);
  const lines: string[] = [];
  for (let i = 0; i < bytes.length; i += 8) {
    const bits = bytes
      .slice(i, i + 8)
      .map((b) => parseInt(b, 16).toString(2).padStart(8, "0"))
      .join(" ");
    lines.push(`${String(i * 8).padStart(6, " ")}  ${bits}`);
  }
  return lines.join("\n");
}

/** Cuántos bits valen 1 en los bytes dados (hexadecimal con espacios). */
export function bitCount(hex: string): number {
  let n = 0;
  for (const b of hex.trim().split(/\s+/).filter(Boolean)) {
    for (let v = parseInt(b, 16); v > 0; v >>= 1) n += v & 1;
  }
  return n;
}

export function hexLines(hex: string): string {
  const bytes = hex.trim().split(/\s+/).filter(Boolean);
  const lines: string[] = [];
  for (let i = 0; i < bytes.length; i += 16) {
    const offset = i.toString(16).padStart(4, "0");
    lines.push(`${offset}  ${bytes.slice(i, i + 16).join(" ")}`);
  }
  return lines.join("\n");
}

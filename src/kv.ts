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

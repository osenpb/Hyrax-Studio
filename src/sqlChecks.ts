import { uniqueParams } from "./params";
import { alignedCode } from "./sqlscan";

// En producción los avisos vienen apagados: cada fallo queda anotado en el registro del servidor.
const key = (production: boolean) => (production ? "hyrax-sql-checks-prod" : "hyrax-sql-checks");

export function checksEnabled(production: boolean): boolean {
  const stored = localStorage.getItem(key(production));
  return stored === null ? !production : stored === "on";
}

export function setChecksEnabled(production: boolean, enabled: boolean) {
  localStorage.setItem(key(production), enabled ? "on" : "off");
}

/**
 * ¿Merece la pena preguntar por esta sentencia? No si lleva parámetros por rellenar, ni si antes en el script se crea
 * o cambia algo: lo que aún no existe daría avisos falsos.
 */
export function worthChecking(statement: string, before: string): boolean {
  if (uniqueParams(statement).length > 0) return false;
  return !/\b(create|alter|drop|rename|search_path|attach)\b/i.test(alignedCode(before));
}

/** El trozo a subrayar: la palabra que empieza donde apunta el servidor (cuenta caracteres, desde 1). */
export function problemRange(statement: string, position: number | null): { from: number; to: number } | null {
  if (position === null || position < 1) return null;
  const from = Array.from(statement).slice(0, position - 1).join("").length;
  if (from >= statement.length) return null;
  const word = /^(?:"[^"]*"|[A-Za-z0-9_$\u0080-￿]+|\S)/.exec(statement.slice(from));
  return { from, to: from + Math.max(1, word?.[0].length ?? 1) };
}

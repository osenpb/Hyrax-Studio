// Redacción de los hallazgos de la revisión de diseño. El backend entrega reglas y datos; aquí se convierten en
// frases (traducibles) y se describe por qué importa cada regla.

import type { ReviewFinding } from "./api";
import { bytes } from "./format";
import { t } from "./i18n";

export interface RuleMeta {
  rule: string;
  title: string;
  why: string;
}

/** Reglas en el orden en que se muestran. */
export const RULES: RuleMeta[] = [
  { rule: "no_primary_key", title: "Tablas sin clave primaria", why: "Sin clave primaria no hay forma fiable de identificar una fila: no se puede editar con seguridad, la replicación lógica no funciona y los duplicados pasan sin avisar." },
  { rule: "fk_without_index", title: "Claves foráneas sin índice", why: "Sin un índice que empiece por las columnas de la clave foránea, cada borrado o cambio en la tabla referenciada recorre toda esta tabla, y los JOIN por esa clave son lentos." },
  { rule: "fk_type_mismatch", title: "Claves foráneas con distinto tipo", why: "Si la columna y la que referencia no tienen el mismo tipo, PostgreSQL convierte en cada comparación y puede dejar de usar el índice." },
  { rule: "duplicate_index", title: "Índices duplicados", why: "Dos índices idénticos duplican el espacio y el coste de cada escritura sin dar ninguna ventaja." },
  { rule: "type_money", title: "Tipo money", why: "money depende de la configuración regional del servidor y tiene precisión fija; numeric es exacto y portable." },
  { rule: "type_float_money", title: "Decimales binarios para importes", why: "real y double precision no representan exactamente los decimales (0.1 + 0.2 ≠ 0.3); para dinero conviene numeric." },
  { rule: "type_timetz", title: "Tipo time with time zone", why: "Una hora con zona horaria sin fecha es ambigua (el horario de verano depende del día); casi nunca es lo que se quiere." },
  { rule: "type_timestamp", title: "timestamp sin zona horaria", why: "Guarda la hora tal cual, sin saber de qué zona es; timestamptz guarda un instante y lo muestra en la zona de la sesión." },
  { rule: "type_char", title: "Tipo char(n)", why: "char(n) rellena con espacios hasta n caracteres y no es más rápido que text o varchar. Es válido para códigos de longitud fija." },
  { rule: "type_json", title: "json en vez de jsonb", why: "jsonb se puede indexar, comparar y consultar con más operadores; json guarda el texto tal cual y se reanaliza en cada uso." },
  { rule: "redundant_index", title: "Índices redundantes", why: "Un índice cuyas columnas son el comienzo de otro índice no único lo cubre ese otro: el primero solo cuesta espacio y escrituras." },
  { rule: "unused_index", title: "Índices sin uso", why: "Nunca se han usado desde que se reiniciaron las estadísticas. Comprueba que el período es representativo (un informe mensual, una réplica) antes de borrar." },
  { rule: "missing_fk", title: "Posibles claves foráneas que faltan", why: "La columna termina en _id y existe una tabla con ese nombre, pero no hay restricción: nada impide guardar referencias a filas que no existen. Es una heurística." },
  { rule: "quoted_table", title: "Tablas con nombres que exigen comillas", why: "Con mayúsculas o caracteres especiales hay que escribir el nombre entre comillas en cada consulta." },
  { rule: "quoted_column", title: "Columnas con nombres que exigen comillas", why: "Con mayúsculas o caracteres especiales hay que escribir el nombre entre comillas en cada consulta." },
];

export const ruleMeta = (rule: string): RuleMeta | undefined => RULES.find((r) => r.rule === rule);

export function message(f: ReviewFinding): string {
  const table = `${f.schema}.${f.table}`;
  const col = f.objects[0] ?? "";
  switch (f.rule) {
    case "no_primary_key":
      return t("La tabla {table} no tiene clave primaria.", { table });
    case "fk_without_index":
      return t("La clave foránea {name} de {table} ({cols}) no tiene un índice que la acompañe.", {
        name: f.detail ?? "",
        table,
        cols: f.objects.join(", "),
      });
    case "fk_type_mismatch":
      return t("{table}.{col} es {type} pero referencia {refTable}.{refCol}, que es {refType}.", {
        table,
        col,
        type: f.objects[1] ?? "",
        refTable: f.objects[2] ?? "",
        refCol: f.objects[3] ?? "",
        refType: f.objects[4] ?? "",
      });
    case "duplicate_index":
      return t("Los índices {list} de {table} son idénticos.", { list: f.objects.join(", "), table });
    case "redundant_index":
      return t("El índice {name} de {table} es redundante: {covering} ya lo cubre.", {
        name: f.objects[0] ?? "",
        table,
        covering: f.objects[1] ?? "",
      });
    case "unused_index":
      return t("El índice {name} de {table} no se ha usado ({size}).", {
        name: col,
        table,
        size: bytes(f.detail === null ? null : Number(f.detail)),
      });
    case "type_money":
      return t("{table}.{col} usa money.", { table, col });
    case "type_float_money":
      return t("{table}.{col} es {type} y parece un importe.", { table, col, type: f.detail ?? "" });
    case "type_timetz":
      return t("{table}.{col} usa time with time zone.", { table, col });
    case "type_timestamp":
      return t("{table}.{col} es timestamp sin zona horaria.", { table, col });
    case "type_char":
      return t("{table}.{col} es {type}.", { table, col, type: f.detail ?? "char" });
    case "type_json":
      return t("{table}.{col} es json.", { table, col });
    case "missing_fk":
      return t("{table}.{col} parece apuntar a {target} pero no tiene clave foránea.", { table, col, target: f.objects[1] ?? "" });
    case "quoted_table":
      return t("El nombre de la tabla {table} exige comillas.", { table });
    case "quoted_column":
      return t("El nombre de la columna {table}.{col} exige comillas.", { table, col });
    default:
      return `${f.rule}: ${table}`;
  }
}

/** Todas las correcciones sugeridas, listas para abrir en el editor SQL. */
export function fixScript(findings: ReviewFinding[]): string {
  // Dos reglas pueden sugerir la misma sentencia (un índice duplicado y redundante): se escribe una sola vez.
  const seen = new Set<string>();
  const fixes = findings
    .filter((f) => f.fix && !seen.has(f.fix) && seen.add(f.fix))
    .map((f) => `-- ${message(f)}\n${f.fix}`);
  return fixes.length ? `-- ${t("Revisa cada sentencia antes de ejecutarla: son sugerencias.")}\n\n${fixes.join("\n\n")}\n` : "";
}

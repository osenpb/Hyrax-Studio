import type { CompletionTable } from "./api";
import { tablesIn } from "./joins";
import { alignedCode } from "./sqlscan";
import { statementAt } from "./statements";

export interface Name {
  /** El nombre tal como lo entiende PostgreSQL: sin comillas, y en minúsculas si no las llevaba. */
  value: string;
  from: number;
  to: number;
}

const IDENTIFIER = /"[^"]*"|[A-Za-z_\u0080-￿][A-Za-z0-9_$\u0080-￿]*/g;

export function readName(text: string): string {
  return text.startsWith('"') ? text.slice(1, -1).replace(/""/g, '"') : text.toLowerCase();
}

/** Los nombres encadenados con puntos (`public.orders.id`) y cuál de ellos está en la posición, fuera de cadenas y comentarios. */
export function nameChain(sql: string, pos: number): { names: Name[]; index: number } | null {
  const code = alignedCode(sql);
  let names: Name[] = [];
  const found = () => {
    const index = names.findIndex((n) => pos >= n.from && pos <= n.to);
    return index < 0 ? null : { names, index };
  };
  for (const match of code.matchAll(IDENTIFIER)) {
    const from = match.index;
    const to = from + match[0].length;
    const previous = names[names.length - 1];
    if (previous && !/^\s*\.\s*$/.test(code.slice(previous.to, from))) {
      const hit = found();
      if (hit) return hit;
      names = [];
    }
    names.push({ value: readName(sql.slice(from, to)), from, to });
  }
  return found();
}

/** Entre varias tablas con el mismo nombre gana la de `public`. */
function findTable(tables: CompletionTable[], schema: string | null, name: string): CompletionTable | null {
  const named = tables.filter((t) => t.table === name && (schema === null || t.schema === schema));
  return named.find((t) => t.schema === "public") ?? named[0] ?? null;
}

/**
 * La tabla o vista a la que se refiere el nombre que está en esa posición: `ventas.pedidos`, `pedidos`, el alias de
 * una tabla de la sentencia (`p.total`) o el propio nombre del esquema.
 */
export function tableAt(sql: string, pos: number, tables: CompletionTable[]): CompletionTable | null {
  const chain = nameChain(sql, pos);
  if (!chain) return null;
  const [first, second] = chain.names;
  if (second) {
    const qualified = findTable(tables, first.value, second.value);
    if (qualified) return qualified;
  }
  if (chain.index > 0) return null;
  const refs = tablesIn(statementAt(sql, pos)?.text ?? sql);
  const alias = refs.find((r) => r.alias !== null && r.alias.toLowerCase() === first.value.toLowerCase());
  if (alias) return findTable(tables, alias.schema, alias.table) ?? findTable(tables, alias.schema?.toLowerCase() ?? null, alias.table.toLowerCase());
  const written = refs.find((r) => r.table.toLowerCase() === first.value.toLowerCase());
  return findTable(tables, written?.schema ?? null, first.value);
}

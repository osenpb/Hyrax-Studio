// Dónde está el cursor dentro de una sentencia SQL, para ofrecer primero las palabras clave que tienen sentido ahí:
// tras `FROM` van `JOIN`, `WHERE`…; en un `WHERE`, `AND`, `IN`, `LIKE`…; al empezar, `SELECT`, `INSERT`…

import { codeOnly } from "./sqlscan";

export type Clause =
  | "start"
  | "select"
  | "from"
  | "condition"
  | "group"
  | "order"
  | "limit"
  | "insert"
  | "values"
  | "update"
  | "delete"
  | "returning"
  | "create"
  | "alter"
  | "drop"
  | "with"
  | "other";

const split = (s: string) => s.split(" ").filter(Boolean);

const EXPRESSION = split("and or not in is null like ilike similar between exists any all some case when then else end true false distinct cast");

const KEYWORDS: Record<Clause, Set<string>> = {
  start: new Set(
    split(
      "select with insert update delete create alter drop truncate explain analyze begin commit rollback savepoint release set show grant revoke copy vacuum values table comment lock reindex refresh prepare execute do call listen notify reset discard cluster",
    ),
  ),
  select: new Set([...EXPRESSION, ...split("as from all distinct filter over partition by order asc desc within group lateral")]),
  from: new Set(
    split(
      "as only lateral join inner left right full cross natural outer on using where group order limit offset union intersect except window fetch for tablesample having",
    ),
  ),
  condition: new Set([
    ...EXPRESSION,
    ...split("select from group order by limit offset union intersect except having window fetch for returning asc desc on using join inner left right full"),
  ]),
  group: new Set(split("by rollup cube grouping sets having order limit offset union intersect except window")),
  order: new Set(split("by asc desc nulls first last limit offset fetch for union intersect except")),
  limit: new Set(split("offset fetch rows row only next first all for")),
  insert: new Set(split("into values select default on conflict do nothing update set returning overriding with where")),
  values: new Set(split("default on conflict do nothing update set returning")),
  update: new Set(split("set only from where returning as")),
  delete: new Set(split("from using where returning only as")),
  returning: new Set(split("as")),
  create: new Set(
    split(
      "table index unique view materialized function procedure schema sequence type extension trigger or replace temp temporary unlogged if not exists database role user domain concurrently rule policy publication server foreign aggregate collation",
    ),
  ),
  alter: new Set(
    split(
      "table index view materialized function procedure schema sequence type extension trigger database role user domain add drop column constraint rename to owner set only if exists alter",
    ),
  ),
  drop: new Set(
    split("table index view materialized function procedure schema sequence type extension trigger database role user domain if exists cascade restrict concurrently column constraint policy rule"),
  ),
  with: new Set(split("recursive as materialized not select insert update delete")),
  other: new Set(),
};

/**
 * El texto que cuenta para saber la cláusula: lo que hay dentro del último paréntesis sin cerrar si abre un subselect,
 * o la sentencia entera sin el contenido de los paréntesis ya cerrados (subconsultas, llamadas a función).
 */
function currentScope(code: string): string {
  const chars = Array.from(code);
  const stack: number[] = [];
  for (let i = 0; i < chars.length; i++) {
    if (chars[i] === "(") stack.push(i);
    else if (chars[i] === ")") {
      const open = stack.pop();
      if (open !== undefined) for (let j = open + 1; j < i; j++) if (chars[j] !== "\n") chars[j] = " ";
    }
  }
  if (stack.length === 0) return chars.join("");
  const open = stack[stack.length - 1];
  const inner = chars.slice(open + 1).join("");
  // un paréntesis que no abre un subselect (lista de columnas, llamada a función) pertenece a la cláusula de fuera
  if (/^\s*(select|with|values)\b/i.test(inner)) return inner;
  return chars.slice(0, open).join("") + " " + inner.replace(/[^\n]/g, " ");
}

/** Cláusula en la que se escribe, según lo que hay antes del cursor dentro de su sentencia. */
export function clauseAt(textBefore: string): Clause {
  // solo la sentencia actual: lo que sigue al último `;`
  const code = codeOnly(textBefore);
  const statement = code.slice(code.lastIndexOf(";") + 1);
  const scope = currentScope(statement);
  const tokens = scope.toLowerCase().match(/[a-z_][a-z0-9_]*|[(),]/g) ?? [];
  // la palabra que se está escribiendo no cuenta: aún no es una cláusula
  const typing = /[A-Za-z0-9_]$/.test(scope);
  const words = (typing ? tokens.slice(0, -1) : tokens).filter((w) => w !== "(" && w !== ")" && w !== ",");
  if (words.length === 0) return "start";

  let first = words[0];
  if (first === "explain" || first === "analyze") {
    const rest = words.findIndex((w) => ["select", "insert", "update", "delete", "with"].includes(w));
    if (rest > 0) first = words[rest];
  }
  const ofFirst: Record<string, Clause> = {
    select: "select",
    insert: "insert",
    update: "update",
    delete: "delete",
    create: "create",
    alter: "alter",
    drop: "drop",
    with: "with",
    values: "values",
  };
  let clause: Clause = ofFirst[first] ?? "other";

  for (let i = 0; i < words.length; i++) {
    const w = words[i];
    const prev = words[i - 1];
    if (w === "select") clause = "select";
    else if (w === "from" && prev !== "is" && prev !== "distinct" && clause !== "alter") clause = "from";
    else if (w === "join") clause = "from";
    else if (w === "on" && (clause === "from" || clause === "condition")) clause = "condition";
    else if (w === "where" || w === "having") clause = "condition";
    else if (w === "group" && words[i + 1] === "by") clause = "group";
    else if (w === "order" && words[i + 1] === "by") clause = "order";
    else if (w === "limit" || w === "offset" || w === "fetch") clause = "limit";
    else if (w === "union" || w === "intersect" || w === "except") clause = "start";
    else if (w === "values") clause = "values";
    else if (w === "set" && clause === "update") clause = "condition";
    else if (w === "returning") clause = "returning";
  }
  return clause;
}

/** Palabras clave de la cláusula, en minúsculas; vacío si no se sabe (todas valen). */
export function keywordsFor(clause: Clause): Set<string> {
  return KEYWORDS[clause];
}

import { describe, expect, it } from "vitest";
import type { SchemaChange } from "./api";
import { buildScript, defaultSelection, describeChange, groupChanges, warningText } from "./schemaScript";

const ch = (o: Partial<SchemaChange> & Pick<SchemaChange, "id" | "kind" | "action" | "object" | "order">): SchemaChange => ({
  table: null,
  detail: null,
  statements: [`-- ${o.id}`],
  phase: 10,
  destructive: false,
  warning: null,
  ...o,
});

const changes: SchemaChange[] = [
  ch({ id: "t", kind: "table", action: "create", table: "orders", object: "orders", order: 0, statements: ["CREATE TABLE s.orders (id int);"] }),
  ch({ id: "c", kind: "column", action: "create", table: "orders", object: "total", order: 2, statements: ["ALTER TABLE s.orders ADD COLUMN total int;"], warning: "not_null_no_default", detail: "integer" }),
  ch({ id: "d", kind: "column", action: "drop", table: "customers", object: "old", order: 3, destructive: true, statements: ["ALTER TABLE s.customers DROP COLUMN old;"] }),
  ch({ id: "v", kind: "view", action: "create", object: "report", order: 1, statements: ["CREATE VIEW s.report AS SELECT 1;"] }),
];

describe("describeChange", () => {
  it("dice qué se hace, a qué clase de objeto y cuál", () => {
    expect(describeChange(changes[0])).toBe("Crear tabla orders");
    expect(describeChange(changes[1])).toBe("Crear columna orders.total");
    expect(describeChange(changes[2])).toBe("Eliminar columna customers.old");
    expect(describeChange(changes[3])).toBe("Crear vista report");
    expect(describeChange(ch({ id: "r1", kind: "index", action: "drop", table: "t", object: "i", order: 9, detail: "replace" }))).toBe("Quitar la versión antigua de índice t.i");
    expect(describeChange(ch({ id: "r2", kind: "index", action: "create", table: "t", object: "i", order: 9, detail: "replace" }))).toBe("Crear la versión nueva de índice t.i");
  });
  it("traduce los avisos y deja pasar los códigos que no conoce", () => {
    expect(warningText("type_change")).toMatch(/reescribe/);
    expect(warningText(null)).toBeNull();
    expect(warningText("otro")).toBe("otro");
  });
});

describe("defaultSelection", () => {
  it("marca todo menos lo destructivo", () => {
    expect([...defaultSelection(changes)].sort()).toEqual(["c", "t", "v"]);
  });
});

describe("buildScript", () => {
  const opts = { targetSchema: "dest", sourceLabel: "dev / public", targetLabel: "prod / public" };
  it("ordena por `order`, solo con lo marcado, dentro de una transacción y con el search_path del destino", () => {
    const script = buildScript(changes, new Set(["c", "t", "v"]), opts);
    expect(script).toContain('SET search_path TO "dest";');
    expect(script).toContain("BEGIN;");
    expect(script.trimEnd().endsWith("COMMIT;")).toBe(true);
    const at = (s: string) => script.indexOf(s);
    expect(at("CREATE TABLE s.orders")).toBeLessThan(at("CREATE VIEW s.report"));
    expect(at("CREATE VIEW s.report")).toBeLessThan(at("ADD COLUMN total"));
    expect(script).not.toContain("DROP COLUMN");
    expect(script).toContain("-- Crear columna orders.total (integer)");
    expect(script).toContain("Atención: Columna NOT NULL sin valor por omisión");
    expect(script).toContain("dev / public");
  });
  it("marca lo destructivo cuando se elige", () => {
    const script = buildScript(changes, new Set(["d"]), opts);
    expect(script).toContain("-- Destructivo");
    expect(script).toContain("DROP COLUMN old;");
  });
  it("sin cambios marcados no hay script, y el esquema se escapa", () => {
    expect(buildScript(changes, new Set(), opts)).toBe("");
    expect(buildScript(changes, new Set(["t"]), { ...opts, targetSchema: 'a"b' })).toContain('SET search_path TO "a""b";');
  });
});

describe("groupChanges", () => {
  it("agrupa por tabla (por nombre) y luego por clase de objeto", () => {
    const g = groupChanges(changes);
    expect(g.map((x) => x.title)).toEqual(["customers", "orders", "Vistas"]);
    expect(g[1].changes.map((c) => c.id)).toEqual(["t", "c"]);
  });
});

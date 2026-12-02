import { describe, expect, it } from "vitest";
import { tablesIn } from "./joins";
import { nameChain, tableAt } from "./sqlNames";

const tables = [
  { schema: "public", table: "orders", columns: [] },
  { schema: "audit", table: "orders", columns: [] },
  { schema: "sales", table: "Order Lines", columns: [] },
  { schema: "sales", table: "customers", columns: [] },
];

const at = (sql: string, word: string) => {
  const found = tableAt(sql, sql.indexOf(word) + 1, tables);
  return found ? `${found.schema}.${found.table}` : null;
};

describe("ir a la tabla desde el editor SQL", () => {
  it("resuelve nombres sueltos, con esquema y entre comillas", () => {
    expect(at("SELECT * FROM Orders", "Orders")).toBe("public.orders");
    expect(at("SELECT * FROM audit.orders", "orders")).toBe("audit.orders");
    expect(at("SELECT * FROM audit.orders", "audit")).toBe("audit.orders");
    expect(at('SELECT * FROM sales."Order Lines"', "Order")).toBe("sales.Order Lines");
    expect(at("SELECT * FROM customers", "customers")).toBe("sales.customers");
  });

  it("sigue los alias de la sentencia, también en una columna", () => {
    const sql = 'SELECT l.id, o.total FROM sales."Order Lines" l JOIN audit.orders o ON true';
    expect(at(sql, "l.id")).toBe("sales.Order Lines");
    expect(at(sql, "o.total")).toBe("audit.orders");
    expect(at(sql, "total")).toBeNull();
    expect(at("SELECT orders.id FROM audit.orders", "orders.id")).toBe("audit.orders");
  });

  it("no hace caso a cadenas ni comentarios, aunque haya emojis antes", () => {
    expect(at("SELECT 'orders'", "orders")).toBeNull();
    expect(at("-- orders\nSELECT 1", "orders")).toBeNull();
    const sql = "SELECT '😀😀' FROM orders";
    expect(nameChain(sql, sql.indexOf("orders"))?.names.map((n) => n.value)).toEqual(["orders"]);
  });

  it("las tablas entre comillas conservan su nombre al leer el FROM", () => {
    expect(tablesIn('SELECT * FROM "My Schema"."Order Lines" AS "L"')).toEqual([
      { schema: "My Schema", table: "Order Lines", alias: "L" },
    ]);
  });
});

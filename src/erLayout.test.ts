import { describe, expect, it } from "vitest";
import type { ErRelation, ErTable } from "./api";
import {
  anchorRow,
  assignLayers,
  HEADER_HEIGHT,
  layoutDiagram,
  nodeHeight,
  relationEnds,
  ROW_HEIGHT,
  toMermaid,
  visibleColumns,
} from "./erLayout";

const col = (name: string, o: Partial<{ pk: boolean; fk: boolean; nullable: boolean; type: string }> = {}) => ({
  name,
  dataType: o.type ?? "integer",
  nullable: o.nullable ?? false,
  primaryKey: o.pk ?? false,
  foreignKey: o.fk ?? false,
});
const table = (name: string, columns = [col("id", { pk: true })]): ErTable => ({ schema: "public", name, estimatedRows: null, columns });
const rel = (from: string, to: string, extra: Partial<ErRelation> = {}): ErRelation => ({
  name: `${from}_${to}_fkey`,
  fromSchema: "public",
  fromTable: from,
  fromColumns: [`${to}_id`],
  toSchema: "public",
  toTable: to,
  toColumns: ["id"],
  onDelete: "NO ACTION",
  onUpdate: "NO ACTION",
  optional: false,
  oneToOne: false,
  ...extra,
});

describe("visibleColumns", () => {
  const t = table("orders", [col("id", { pk: true }), col("customer_id", { fk: true }), col("note"), col("total"), col("qty"), col("x")]);
  it("sin «todas» solo muestra las claves", () => {
    const v = visibleColumns(t, false);
    expect(v.columns.map((c) => c.name)).toEqual(["id", "customer_id"]);
    expect(v.hidden).toBe(4);
  });
  it("una tabla sin claves muestra sus primeras columnas", () => {
    const v = visibleColumns(table("log", [col("a"), col("b"), col("c"), col("d")]), false);
    expect(v.columns.map((c) => c.name)).toEqual(["a", "b", "c"]);
  });
  it("con «todas» muestra hasta el máximo y avisa de las ocultas", () => {
    const wide = table("w", Array.from({ length: 40 }, (_, i) => col(`c${i}`)));
    const v = visibleColumns(wide, true);
    expect(v.columns).toHaveLength(30);
    expect(v.hidden).toBe(10);
    expect(nodeHeight(wide, true)).toBeGreaterThan(nodeHeight(table("n"), true));
  });
});

describe("assignLayers", () => {
  it("pone cada tabla a la derecha de las que referencia", () => {
    const layers = assignLayers(["c", "o", "i"], [
      { from: "o", to: "c" },
      { from: "i", to: "o" },
    ]);
    expect([layers.get("c"), layers.get("o"), layers.get("i")]).toEqual([0, 1, 2]);
  });
  it("usa el camino más largo cuando hay varios padres", () => {
    const layers = assignLayers(["a", "b", "c"], [
      { from: "c", to: "a" },
      { from: "c", to: "b" },
      { from: "b", to: "a" },
    ]);
    expect(layers.get("c")).toBe(2);
  });
  it("no se cuelga con ciclos ni autorreferencias", () => {
    const layers = assignLayers(["a", "b"], [
      { from: "a", to: "b" },
      { from: "b", to: "a" },
      { from: "a", to: "a" },
    ]);
    expect(layers.size).toBe(2);
  });
});

describe("layoutDiagram", () => {
  const item = (key: string, h = 60) => ({ key, w: 230, h });
  it("separa las capas en x y no solapa tablas de la misma capa", () => {
    const l = layoutDiagram([item("c"), item("o"), item("i"), item("p")], [
      { from: "o", to: "c" },
      { from: "i", to: "o" },
      { from: "i", to: "p" },
    ]);
    const n = (k: string) => l.nodes.get(k)!;
    expect(n("c").x).toBeLessThan(n("o").x);
    expect(n("o").x).toBeLessThan(n("i").x);
    expect(n("p").x).toBe(n("c").x);
    const sameLayer = [n("c"), n("p")].sort((a, b) => a.y - b.y);
    expect(sameLayer[0].y + sameLayer[0].h).toBeLessThan(sameLayer[1].y);
    expect(l.width).toBeGreaterThan(0);
  });
  it("las tablas sin relaciones van debajo, en cuadrícula, sin solaparse", () => {
    const l = layoutDiagram([item("a"), item("b"), item("x"), item("y"), item("z")], [{ from: "b", to: "a" }]);
    const linkedBottom = Math.max(l.nodes.get("a")!.y + 60, l.nodes.get("b")!.y + 60);
    for (const k of ["x", "y", "z"]) expect(l.nodes.get(k)!.y).toBeGreaterThan(linkedBottom);
    const boxes = [...l.nodes.values()];
    for (let i = 0; i < boxes.length; i++) {
      for (let j = i + 1; j < boxes.length; j++) {
        const a = boxes[i];
        const b = boxes[j];
        const overlap = a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
        expect(overlap, `${a.key} y ${b.key}`).toBe(false);
      }
    }
  });
  it("sin relaciones coloca todo en cuadrícula y sin tablas devuelve un lienzo vacío", () => {
    expect(layoutDiagram([item("a"), item("b")], []).nodes.size).toBe(2);
    const empty = layoutDiagram([], []);
    expect(empty.nodes.size).toBe(0);
    expect(empty.width).toBe(0);
  });
  it("ignora las relaciones con tablas que no están en el diagrama", () => {
    const l = layoutDiagram([item("a")], [{ from: "a", to: "fuera" }]);
    expect(l.nodes.size).toBe(1);
  });
});

describe("anclas de las relaciones", () => {
  const t = table("orders", [col("id", { pk: true }), col("customer_id", { fk: true })]);
  it("ancla en la fila de la columna y, si no se ve, en la cabecera", () => {
    expect(anchorRow(t, false, ["customer_id"])).toBe(1);
    expect(anchorRow(t, false, ["note"])).toBe(-1);
  });
  it("conecta los lados enfrentados", () => {
    const left = { key: "c", x: 0, y: 0, w: 230, h: 100 };
    const right = { key: "o", x: 340, y: 50, w: 230, h: 100 };
    const { a, b } = relationEnds(right, 1, left, 0);
    expect(a.x).toBe(340);
    expect(a.side).toBe(-1);
    expect(b.x).toBe(230);
    expect(b.side).toBe(1);
    expect(a.y).toBe(50 + HEADER_HEIGHT + ROW_HEIGHT + ROW_HEIGHT / 2);
  });
});

describe("toMermaid", () => {
  it("escribe las relaciones y las columnas con sus claves", () => {
    const text = toMermaid(
      [table("customers"), table("orders", [col("id", { pk: true }), col("customer_id", { fk: true, type: "character varying(10)" })])],
      [rel("orders", "customers")],
    );
    expect(text.startsWith("erDiagram\n")).toBe(true);
    expect(text).toContain('public_customers ||--o{ public_orders : "orders_customers_fkey"');
    expect(text).toContain("integer id PK");
    expect(text).toContain("character_varying_10 customer_id FK");
  });
  it("marca la relación opcional y la uno a uno", () => {
    const text = toMermaid([], [rel("a", "b", { optional: true, oneToOne: true })]);
    expect(text).toContain("public_b |o--o| public_a");
  });
});

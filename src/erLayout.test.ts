import { describe, expect, it } from "vitest";
import type { ErRelation, ErTable } from "./api";
import {
  anchorRow,
  assignLayers,
  HEADER_HEIGHT,
  layoutDiagram,
  nodeHeight,
  nodeWidth,
  relationEnds,
  relationPath,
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
    const v = visibleColumns(t, "keys");
    expect(v.columns.map((c) => c.name)).toEqual(["id", "customer_id"]);
    expect(v.hidden).toBe(4);
  });
  it("una tabla sin claves muestra sus primeras columnas", () => {
    const v = visibleColumns(table("log", [col("a"), col("b"), col("c"), col("d")]), "keys");
    expect(v.columns.map((c) => c.name)).toEqual(["a", "b", "c"]);
  });
  it("con «todas» muestra hasta el máximo y avisa de las ocultas", () => {
    const wide = table("w", Array.from({ length: 40 }, (_, i) => col(`c${i}`)));
    const v = visibleColumns(wide, "all");
    expect(v.columns).toHaveLength(30);
    expect(v.hidden).toBe(10);
    expect(nodeHeight(wide, "all")).toBeGreaterThan(nodeHeight(table("n"), "all"));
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
    // «p» solo lo usa «i», así que se acerca a su capa en lugar de quedar lejos con una línea larga
    expect(n("p").x).toBe(n("o").x);
    const sameLayer = [n("o"), n("p")].sort((a, b) => a.y - b.y);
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

describe("layoutDiagram: orden inicial", () => {
  const item = (key: string) => ({ key, w: 230, h: 60 });
  const overlaps = (l: ReturnType<typeof layoutDiagram>) => {
    const boxes = [...l.nodes.values()];
    for (let i = 0; i < boxes.length; i++) {
      for (let j = i + 1; j < boxes.length; j++) {
        const a = boxes[i];
        const b = boxes[j];
        if (a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h) return `${a.key} y ${b.key}`;
      }
    }
    return null;
  };
  it("una relación que salta capas lleva puntos de paso que cruzan la columna por un hueco libre", () => {
    const l = layoutDiagram([item("a"), item("b"), item("c"), item("d")], [
      { from: "b", to: "a" },
      { from: "c", to: "b" },
      { from: "c", to: "a" },
      { from: "d", to: "b" },
    ]);
    const via = l.waypoints[2];
    expect(via.length).toBe(2);
    expect(via[0].y).toBe(via[1].y);
    // de `from` (derecha) hacia `to` (izquierda)
    expect(via[0].x).toBeGreaterThan(via[1].x);
    const colB = [...l.nodes.values()].filter((n) => n.x === l.nodes.get("b")!.x);
    for (const n of colB) expect(via[0].y < n.y || via[0].y > n.y + n.h, n.key).toBe(true);
    expect(l.waypoints[0]).toEqual([]);
  });
  it("los grupos de tablas sin relación entre sí no se solapan y comparten el lienzo", () => {
    const l = layoutDiagram(
      ["a", "b", "c", "d", "e", "f"].map(item),
      [
        { from: "b", to: "a" },
        { from: "d", to: "c" },
        { from: "f", to: "e" },
      ],
    );
    expect(overlaps(l)).toBeNull();
    const ys = new Set([...l.nodes.values()].map((n) => Math.round(n.y)));
    expect(ys.size).toBeGreaterThan(0);
  });
  it("un esquema grande con ciclos y autorreferencias no solapa tablas y mantiene el sentido de las capas", () => {
    const keys = Array.from({ length: 60 }, (_, i) => `t${String(i).padStart(2, "0")}`);
    const rels = keys.flatMap((k, i) => [
      ...(i > 0 ? [{ from: k, to: keys[Math.floor(i / 3)] }] : []),
      ...(i % 7 === 0 && i > 0 ? [{ from: keys[Math.floor(i / 3)], to: k }] : []), // ciclos
      ...(i % 11 === 0 ? [{ from: k, to: k }] : []),
      ...(i > 10 ? [{ from: k, to: keys[i % 5] }] : []),
    ]);
    const l = layoutDiagram(keys.map(item), rels);
    expect(l.nodes.size).toBe(60);
    expect(overlaps(l)).toBeNull();
    for (const r of rels) if (r.from === r.to) expect(l.waypoints[rels.indexOf(r)]).toEqual([]);
    for (const p of l.waypoints.flat()) expect(Number.isFinite(p.x + p.y)).toBe(true);
  });
  it("las capas no se cruzan más de lo necesario en un árbol", () => {
    const l = layoutDiagram(["r", "x", "y", "x1", "x2", "y1", "y2"].map(item), [
      { from: "x", to: "r" },
      { from: "y", to: "r" },
      { from: "x1", to: "x" },
      { from: "x2", to: "x" },
      { from: "y1", to: "y" },
      { from: "y2", to: "y" },
    ]);
    const n = (k: string) => l.nodes.get(k)!;
    const above = n("x").y < n("y").y;
    for (const c of ["x1", "x2"]) expect(n(c).y < n("y").y).toBe(above ? true : n(c).y > n("y").y);
    const top = Math.max(n("x1").y, n("x2").y);
    const bottom = Math.min(n("y1").y, n("y2").y);
    expect(above ? top < bottom : n("y1").y < n("x1").y).toBe(true);
  });
});

describe("modos de columnas", () => {
  const t = table("orders", [col("id", { pk: true }), col("customer_id", { fk: true }), col("note")]);
  it("«names» no dibuja columnas y la tarjeta queda baja y estrecha", () => {
    const v = visibleColumns(t, "names");
    expect(v.columns).toEqual([]);
    expect(v.hidden).toBe(3);
    expect(nodeHeight(t, "names")).toBeLessThan(nodeHeight(t, "keys"));
    expect(nodeWidth("names")).toBeLessThan(nodeWidth("keys"));
    expect(anchorRow(t, "names", ["customer_id"])).toBe(-1);
  });
});

describe("anclas en vertical", () => {
  it("la línea sale por el borde de arriba o de abajo, al centro de la tabla", () => {
    const parent = { key: "c", x: 0, y: 0, w: 230, h: 100 };
    const child = { key: "o", x: 0, y: 300, w: 230, h: 100 };
    const { a, b } = relationEnds(child, 1, parent, 0, true);
    expect(a).toMatchObject({ x: 115, y: 300, axis: "y", side: -1 });
    expect(b).toMatchObject({ x: 115, y: 100, axis: "y", side: 1 });
    expect(relationPath(a, b)).toContain("C 115 ");
  });
});

describe("anclas de las relaciones", () => {
  const t = table("orders", [col("id", { pk: true }), col("customer_id", { fk: true })]);
  it("ancla en la fila de la columna y, si no se ve, en la cabecera", () => {
    expect(anchorRow(t, "keys", ["customer_id"])).toBe(1);
    expect(anchorRow(t, "keys", ["note"])).toBe(-1);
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

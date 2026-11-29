import { describe, expect, it } from "vitest";
import type { ErRelation, ErTable } from "./api";
import { CORE_GROUP, groupByPrefix, groupByRelations, OTHER_GROUP, stem } from "./erGroups";
import { layoutDiagram } from "./erLayout";

const table = (name: string): ErTable => ({
  schema: "public",
  name,
  estimatedRows: null,
  columns: [{ name: "id", dataType: "integer", nullable: false, primaryKey: true, foreignKey: false }],
});
const rel = (from: string, to: string): ErRelation => ({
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
});
const k = (n: string) => `public.${n}`;

describe("stem", () => {
  it("quita el plural para unir articulo y articulos", () => {
    expect(stem("articulos")).toBe("articulo");
    expect(stem("categories")).toBe("category");
    expect(stem("addresses")).toBe("address");
    expect(stem("address")).toBe("address");
    expect(stem("id")).toBe("id");
  });
});

describe("groupByPrefix", () => {
  const tables = ["articulos", "articulo_versiones", "articulo_tags", "user_roles", "user_sessions", "users", "audit_log", "settings"].map(table);
  const { of, labels } = groupByPrefix(tables);
  it("une por prefijo y suma la tabla sin prefijo que se llama igual", () => {
    expect(of.get(k("articulo_versiones"))).toBe(of.get(k("articulos")));
    expect(of.get(k("articulo_tags"))).toBe(of.get(k("articulos")));
    expect(of.get(k("user_roles"))).toBe(of.get(k("users")));
    expect(of.get(k("user_roles"))).not.toBe(of.get(k("articulos")));
    expect(labels.get(of.get(k("articulos"))!)).toBe("articulo");
  });
  it("lo que no forma dominio de al menos dos tablas va a «otras»", () => {
    expect(of.get(k("audit_log"))).toBe(OTHER_GROUP);
    expect(of.get(k("settings"))).toBe(OTHER_GROUP);
    expect(of.size).toBe(tables.length);
  });
});

describe("groupByRelations", () => {
  const names = ["u", "o1", "o2", "o3", "p1", "p2", "p3", "alone", ...Array.from({ length: 10 }, (_, i) => `x${i}`)];
  const tables = names.map(table);
  // dos grupos densos (o*, p*) y una tabla (u) a la que apunta casi todo
  const relations = [
    rel("o2", "o1"), rel("o3", "o1"), rel("o3", "o2"),
    rel("p2", "p1"), rel("p3", "p1"), rel("p3", "p2"),
    ...names.filter((n) => n !== "u" && n !== "alone").map((n) => rel(n, "u")),
  ];
  const { of, labels } = groupByRelations(tables, relations);
  it("separa las comunidades y aparta la tabla muy referenciada en el núcleo", () => {
    expect(of.get(k("u"))).toBe(CORE_GROUP);
    expect(of.get(k("o2"))).toBe(of.get(k("o1")));
    expect(of.get(k("o3"))).toBe(of.get(k("o1")));
    expect(of.get(k("p2"))).toBe(of.get(k("p1")));
    expect(of.get(k("o1"))).not.toBe(of.get(k("p1")));
  });
  it("nombra cada dominio con su tabla más referenciada y manda las sueltas a «otras»", () => {
    expect(labels.get(of.get(k("o1"))!)).toBe("o1");
    expect(labels.get(of.get(k("p1"))!)).toBe("p1");
    expect(of.get(k("alone"))).toBe(OTHER_GROUP);
    expect(of.get(k("x3"))).toBe(OTHER_GROUP);
  });
});

describe("layoutDiagram con dominios y en vertical", () => {
  const item = (key: string) => ({ key, w: 230, h: 60 });
  const keys = ["a1", "a2", "b1", "b2", "c"];
  const rels = [
    { from: "a2", to: "a1" },
    { from: "b2", to: "b1" },
    { from: "b1", to: "a1" },
    { from: "c", to: "b2" },
  ];
  const groups = new Map([["a1", "A"], ["a2", "A"], ["b1", "B"], ["b2", "B"], ["c", "C"]]);

  it("cada tabla queda dentro del recuadro de su dominio y los recuadros no se solapan", () => {
    const l = layoutDiagram(keys.map(item), rels, { groups });
    expect(l.boxes).toHaveLength(3);
    for (const [key, g] of groups) {
      const n = l.nodes.get(key)!;
      const b = l.boxes.find((x) => x.id === g)!;
      expect(n.x).toBeGreaterThanOrEqual(b.x);
      expect(n.y).toBeGreaterThan(b.y);
      expect(n.x + n.w).toBeLessThanOrEqual(b.x + b.w);
      expect(n.y + n.h).toBeLessThanOrEqual(b.y + b.h);
    }
    for (let i = 0; i < l.boxes.length; i++) {
      for (let j = i + 1; j < l.boxes.length; j++) {
        const a = l.boxes[i];
        const b = l.boxes[j];
        expect(a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h, `${a.id} y ${b.id}`).toBe(false);
      }
    }
  });
  it("sin dominios, o con uno solo, no hay recuadros", () => {
    expect(layoutDiagram(keys.map(item), rels).boxes).toEqual([]);
    expect(layoutDiagram(keys.map(item), rels, { groups: new Map(keys.map((x) => [x, "A"])) }).boxes).toEqual([]);
  });
  it("en vertical las referenciadas quedan arriba y las que apuntan a ellas debajo", () => {
    const l = layoutDiagram(keys.map(item), rels, { vertical: true });
    const n = (x: string) => l.nodes.get(x)!;
    expect(n("a1").y).toBeLessThan(n("b1").y);
    expect(n("b1").y).toBeLessThan(n("b2").y);
    expect(n("b2").y).toBeLessThan(n("c").y);
    const h = layoutDiagram(keys.map(item), rels);
    expect(l.width).toBeLessThan(h.width);
  });
});

describe("rendimiento con el máximo de tablas", () => {
  // 150 tablas (el tope del diagrama) con claves entre ellas, como en un esquema real de tamaño grande
  const names = Array.from({ length: 150 }, (_, i) => `mod${i % 12}_t${i}`);
  const rels: ErRelation[] = [];
  names.forEach((n, i) => {
    if (i >= 12) rels.push(rel(n, names[(i * 7) % i]));
    if (i >= 30) rels.push(rel(n, names[(i * 13) % 30]));
  });
  const items = names.map((n) => ({ key: k(n), w: 230, h: 100 + (n.length % 5) * 22 }));
  const edges = rels.map((r) => ({ from: `public.${r.fromTable}`, to: `public.${r.toTable}` }));

  it("ordena 150 tablas horizontal, vertical y agrupadas en pocos segundos", () => {
    const t0 = performance.now();
    const h = layoutDiagram(items, edges);
    const v = layoutDiagram(items, edges, { vertical: true });
    const tables = names.map(table);
    const groups = groupByPrefix(tables).of;
    const g = layoutDiagram(items, edges, { groups });
    const ms = performance.now() - t0;
    expect(h.nodes.size).toBe(150);
    expect(v.nodes.size).toBe(150);
    expect(g.nodes.size).toBe(150);
    expect(g.boxes.length).toBeGreaterThan(1);
    // margen amplio para que no falle en una máquina lenta; lo que importa es que no sea del orden de minutos
    expect(ms).toBeLessThan(15000);
    console.info(`layout de 150 tablas (3 variantes): ${ms.toFixed(0)} ms`);
  });
});

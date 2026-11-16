import { describe, expect, it } from "vitest";
import { inferSchema } from "./mongoSchema";

const int = (n: number) => ({ $numberInt: String(n) });

describe("inferSchema", () => {
  const docs = [
    { _id: { $oid: "507f1f77bcf86cd799439011" }, name: "Ana", age: int(30), addr: { city: "Lima" }, tags: ["a", "b"] },
    { _id: { $oid: "507f1f77bcf86cd799439012" }, name: "Beto", age: "41", items: [{ sku: "x" }, { sku: "y" }] },
    { _id: { $oid: "507f1f77bcf86cd799439013" }, name: null },
  ];
  const { fields, truncated } = inferSchema(docs);
  const field = (path: string) => fields.find((f) => f.path === path)!;

  it("cuenta en cuántos documentos aparece cada campo", () => {
    expect(truncated).toBe(false);
    expect(field("_id").documents).toBe(3);
    expect(field("_id").presence).toBeCloseTo(100);
    expect(field("age").documents).toBe(2);
    expect(field("age").presence).toBeCloseTo(66.7, 1);
    expect(field("addr.city").documents).toBe(1);
  });

  it("registra todos los tipos de un campo con su proporción", () => {
    expect(field("age").types.map((t) => [t.kind, t.count])).toEqual([
      ["Int32", 1],
      ["String", 1],
    ]);
    expect(field("age").types[0].percent).toBeCloseTo(50);
    expect(field("name").types.map((t) => t.kind).sort()).toEqual(["Null", "String"]);
    expect(field("_id").types[0].kind).toBe("ObjectId");
  });

  it("recorre objetos y arreglos con rutas claras", () => {
    expect(field("addr").types[0].kind).toBe("Object");
    expect(field("tags").types[0].kind).toBe("Array");
    expect(field("tags[]").types[0]).toMatchObject({ kind: "String", count: 2 });
    expect(field("items[].sku").documents).toBe(1);
    expect(field("items[].sku").types[0].count).toBe(2);
    expect(field("addr.city").depth).toBe(1);
    expect(field("_id").depth).toBe(0);
  });

  it("deja _id primero y los hijos después de su padre", () => {
    const paths = fields.map((f) => f.path);
    expect(paths[0]).toBe("_id");
    expect(paths.indexOf("addr.city")).toBe(paths.indexOf("addr") + 1);
  });

  it("una muestra vacía no da campos", () => {
    expect(inferSchema([]).fields).toEqual([]);
  });

  it("limita la cantidad de campos distintos", () => {
    const wide = [Object.fromEntries(Array.from({ length: 600 }, (_, i) => [`f${i}`, i]))];
    const r = inferSchema(wide);
    expect(r.fields.length).toBe(500);
    expect(r.truncated).toBe(true);
  });
});

import { describe, expect, it } from "vitest";
import { suggestShell } from "./mongoShellSuggest";

const ctx = { collections: ["users", "orders", "order-items"], databases: ["shop", "admin"] };
const labels = (text: string) => suggestShell(text, text.length, ctx)?.items.map((i) => i.label) ?? null;

describe("sugerencias del shell de MongoDB", () => {
  it("ofrece las colecciones y los métodos de db después de «db.»", () => {
    expect(labels("db.")).toEqual(["users", "orders", "getCollection(", "getCollectionNames()", "getName()"]);
    expect(labels("db.us")).toEqual(["users"]);
    expect(labels("db.getC")).toEqual(["getCollection(", "getCollectionNames()"]);
  });

  it("ofrece los métodos de lectura después de la colección", () => {
    expect(labels("db.users.")).toContain("find(");
    expect(labels("db.users.fi")).toEqual(["find(", "findOne("]);
    expect(labels('db.getCollection("order-items").agg')).toEqual(["aggregate("]);
    expect(labels('db["users"].cou')).toEqual(["countDocuments("]);
  });

  it("ofrece los métodos del cursor después de find()", () => {
    expect(labels("db.users.find({ a: 1 }).so")).toEqual(["sort("]);
    expect(labels("db.users.find().")).toContain("limit(");
  });

  it("completa show, use y los nombres dentro de getCollection", () => {
    expect(labels("show ")).toEqual(["dbs", "collections"]);
    expect(labels("show co")).toEqual(["collections"]);
    expect(labels("use s")).toEqual(["shop"]);
    expect(labels('db.getCollection("or')).toEqual(["orders", "order-items"]);
  });

  it("no sugiere nada donde no corresponde", () => {
    expect(labels("")).toBeNull();
    expect(labels("db.users.find({ na")).toBeNull();
    expect(labels("db.zzz")).toBeNull();
  });

  it("reemplaza también el resto de la palabra bajo el cursor", () => {
    const r = suggestShell("db.usxyz", 5, ctx);
    expect(r).toMatchObject({ from: 3, to: 8 });
  });
});

// @vitest-environment jsdom
import { beforeEach, describe, expect, it } from "vitest";
import { clearPositionsOf, loadPositions, MAX_REMEMBERED, positionsKey, savePositions } from "./erPositions";

const shape = { columns: "keys", vertical: false, grouping: "none" };
const keys = new Set(["public.a", "public.b"]);

describe("erPositions", () => {
  beforeEach(() => localStorage.clear());

  it("remembers moved tables for the same shape", () => {
    const key = positionsKey("p1::db", "public", undefined);
    savePositions(key, shape, { "public.a": { x: 10, y: 20 } });
    expect(loadPositions(key, shape, keys)).toEqual({ "public.a": { x: 10, y: 20 } });
  });

  it("drops them when the shape changes or a table is gone", () => {
    const key = positionsKey("p1::db", "public", "a");
    savePositions(key, shape, { "public.a": { x: 1, y: 2 }, "public.gone": { x: 3, y: 4 } });
    expect(loadPositions(key, { ...shape, vertical: true }, keys)).toEqual({});
    expect(loadPositions(key, { ...shape, grouping: "prefix" }, keys)).toEqual({});
    expect(loadPositions(key, shape, keys)).toEqual({ "public.a": { x: 1, y: 2 } });
  });

  it("forgets the entry when nothing is moved and survives corrupt data", () => {
    const key = positionsKey("p1::db", "public", undefined);
    savePositions(key, shape, { "public.a": { x: 1, y: 1 } });
    savePositions(key, shape, {});
    expect(localStorage.getItem(key)).toBeNull();
    localStorage.setItem(key, "{no es json");
    expect(loadPositions(key, shape, keys)).toEqual({});
    localStorage.setItem(key, JSON.stringify({ shape: "keys|h|none", at: 1, moved: { "public.a": { x: "a" } } }));
    expect(loadPositions(key, shape, keys)).toEqual({});
  });

  it("keeps a bounded number of diagrams and clears by connection", () => {
    for (let i = 0; i < MAX_REMEMBERED + 5; i++) savePositions(positionsKey("c" + i, "s", undefined), shape, { k: { x: 1, y: 1 } });
    const left = Array.from({ length: localStorage.length }, (_, i) => localStorage.key(i)).filter((k) => k?.startsWith("hyrax-er:"));
    expect(left.length).toBe(MAX_REMEMBERED);
    savePositions(positionsKey("zz::db", "s", undefined), shape, { k: { x: 1, y: 1 } });
    clearPositionsOf("zz::db");
    expect(localStorage.getItem(positionsKey("zz::db", "s", undefined))).toBeNull();
  });
});

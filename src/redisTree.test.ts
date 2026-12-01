import { describe, expect, it } from "vitest";
import type { KvKeyItem } from "./api";
import { buildKeyTree, escapeGlob, flattenKeyTree, folderPattern } from "./redisTree";

const k = (key: string): KvKeyItem => ({ key, kind: "string", lossy: false, hex: null, ttlMs: null }) as KvKeyItem;
const names = (keys: string[], open: string[] = []) =>
  flattenKeyTree(buildKeyTree(keys.map(k)), new Set(open), 0).map((e) =>
    e.type === "folder" ? `${e.depth}:${e.name}/(${e.count})` : `${e.depth}:${e.name}`,
  );

describe("árbol de claves por carpetas", () => {
  it("agrupa por «:» con contadores y solo muestra lo abierto", () => {
    const keys = ["user:1:name", "user:1:mail", "user:2:name", "session:abc", "solo"];
    expect(names(keys)).toEqual(["0:session/(1)", "0:user/(3)", "0:solo"]);
    expect(names(keys, ["user"])).toEqual(["0:session/(1)", "0:user/(3)", "1:1/(2)", "1:2/(1)", "0:solo"]);
    expect(names(keys, ["user", "user:1"])).toContain("2:mail");
  });

  it("una clave con separadores al principio, al final o repetidos no crea carpetas vacías", () => {
    expect(names([":a", "a:", "a::b", "x:y"])).toEqual(["0:x/(1)", "0::a", "0:a:", "0:a::b"]);
  });

  it("una carpeta y una clave pueden llamarse igual", () => {
    expect(names(["a", "a:b"], ["a"])).toEqual(["0:a/(1)", "1:b", "0:a"]);
  });

  it("el patrón de una carpeta escapa los caracteres especiales", () => {
    expect(folderPattern("user")).toBe("user:*");
    expect(folderPattern("a*b")).toBe("a\\*b:*");
    expect(escapeGlob("x[1]?\\")).toBe("x\\[1\\]\\?\\\\");
  });
});

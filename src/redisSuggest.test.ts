import { describe, expect, it } from "vitest";
import { COMMANDS, suggestRedis, wordAt } from "./redisSuggest";

const keys = ["user:1", "user:2", "session:abc", "greeting"];

describe("autocompletado de la consola de Redis", () => {
  it("la primera palabra completa órdenes sin importar las mayúsculas", () => {
    const r = suggestRedis("hg", 2, false, keys)!;
    expect(r.items.map((i) => i.label)).toEqual(["HGET", "HGETALL"]);
    expect([r.from, r.to]).toEqual([0, 2]);
    expect(r.items[0].insert).toBe("HGET ");
    expect(suggestRedis("", 0, false, keys)).toBeNull();
    expect(suggestRedis("", 0, true, keys)!.items.length).toBeGreaterThan(20);
    expect(suggestRedis("zzz", 3, false, keys)).toBeNull();
  });

  it("una orden ya escrita completa y única no se vuelve a sugerir", () => {
    expect(suggestRedis("PING", 4, false, keys)).toBeNull();
  });

  it("nunca sugiere las órdenes que la consola bloquea", () => {
    const all = Object.values(COMMANDS).flat();
    for (const blocked of ["FLUSHALL", "FLUSHDB", "CONFIG", "EVAL", "KEYS", "SHUTDOWN", "DEBUG", "MONITOR", "SUBSCRIBE", "SELECT", "MULTI"]) {
      expect(all).not.toContain(blocked);
    }
  });

  it("las demás palabras sugieren claves conocidas y respetan el cursor", () => {
    const r = suggestRedis("GET us", 6, false, keys)!;
    expect(r.items.map((i) => i.label)).toEqual(["user:1", "user:2"]);
    expect([r.from, r.to]).toEqual([4, 6]);
    expect(suggestRedis("GET ", 4, false, keys)).toBeNull();
    expect(suggestRedis("GET ", 4, true, keys)!.items).toHaveLength(4);
    // Entre comillas se está escribiendo un valor.
    expect(suggestRedis('SET "us', 7, false, keys)).toBeNull();
    // Una clave que ya está escrita entera no se repite.
    expect(suggestRedis("GET greeting", 12, false, keys)).toBeNull();
  });

  it("calcula la palabra bajo el cursor", () => {
    expect(wordAt("SET a  bc", 9)).toMatchObject({ index: 2, word: "bc", from: 7, to: 9 });
    expect(wordAt("  GE", 4)).toMatchObject({ index: 0, word: "GE" });
  });
});

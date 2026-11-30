import { describe, expect, it } from "vitest";
import { formatBytes, formatDuration, formatTtl, parseFieldLines, parseSeconds } from "./kv";

describe("utilidades de Redis", () => {
  it("la duración usa las dos unidades más grandes", () => {
    expect(formatDuration(0)).toBe("0 s");
    expect(formatDuration(45_000)).toBe("45 s");
    expect(formatDuration(90_000)).toBe("1 min 30 s");
    expect(formatDuration(3_600_000)).toBe("1 h");
    expect(formatDuration(3_900_000)).toBe("1 h 5 min");
    expect(formatDuration(90_000_000)).toBe("1 d 1 h");
    expect(formatDuration(-5)).toBe("0 s");
  });

  it("la caducidad distingue «no caduca» de una duración", () => {
    expect(formatTtl(null)).toBe("Sin caducidad");
    expect(formatTtl(3_600_000)).toBe("Caduca en 1 h");
  });

  it("los tamaños se escriben con su unidad", () => {
    expect(formatBytes(null)).toBeUndefined();
    expect(formatBytes(0)).toBe("0 B");
    expect(formatBytes(900)).toBe("900 B");
    expect(formatBytes(1536)).toBe("1.5 KB");
    expect(formatBytes(20 * 1024 * 1024)).toBe("20 MB");
  });

  it("las líneas campo=valor separan por el primer =", () => {
    expect(parseFieldLines("a=1\nb=x=y\n\nc=")).toEqual([
      ["a", "1"],
      ["b", "x=y"],
      ["c", ""],
    ]);
    expect(parseFieldLines("a=1\r\nb=2")).toEqual([
      ["a", "1"],
      ["b", "2"],
    ]);
    expect(() => parseFieldLines("sin igual")).toThrow(/línea 1/);
    expect(() => parseFieldLines("a=1\n=vacío")).toThrow(/línea 2/);
    expect(() => parseFieldLines("  \n")).toThrow(/al menos un campo/);
  });

  it("los segundos de la caducidad: vacío quita, o un entero positivo", () => {
    expect(parseSeconds("")).toBeNull();
    expect(parseSeconds("  ")).toBeNull();
    expect(parseSeconds("60")).toBe(60);
    for (const bad of ["0", "-5", "1.5", "abc", "1e3"]) expect(() => parseSeconds(bad), bad).toThrow(/segundos enteros/);
  });
});

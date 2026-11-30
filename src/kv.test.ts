import { describe, expect, it } from "vitest";
import { compactJson, formatBytes, formatDuration, formatJsonForSave, formatTtl, hexLines, isCompactJson, parseFieldLines, parseJsonContainer, parseSeconds, prettyJson } from "./kv";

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

  it("solo un objeto o una lista cuentan como JSON para el visor", () => {
    expect(parseJsonContainer('{"a":1,"b":[true,null]}')).toEqual({ a: 1, b: [true, null] });
    expect(parseJsonContainer("  [1, 2]  ")).toEqual([1, 2]);
    for (const no of ["42", '"texto"', "true", "null", "hola", "{roto", "[1,", ""]) expect(parseJsonContainer(no), no).toBeNull();
  });

  it("el JSON se embellece, se compacta y se reconoce el formato en que estaba", () => {
    const value = { a: 1, b: [1, 2] };
    expect(prettyJson(value)).toBe('{\n  "a": 1,\n  "b": [\n    1,\n    2\n  ]\n}');
    expect(compactJson(value)).toBe('{"a":1,"b":[1,2]}');
    expect(isCompactJson('{"a":1}')).toBe(true);
    expect(isCompactJson('{\n  "a": 1\n}')).toBe(false);
  });

  it("al guardar JSON se valida y se elige el formato", () => {
    expect(formatJsonForSave('{ "a" : 1 }', true)).toBe('{"a":1}');
    expect(formatJsonForSave('{"a":1}', false)).toBe('{\n  "a": 1\n}');
    expect(() => formatJsonForSave("{roto", true)).toThrow(/JSON no es válido/);
    expect(() => formatJsonForSave("42", true)).toThrow(/objeto o una lista/);
    expect(() => formatJsonForSave('"x"', false)).toThrow(/objeto o una lista/);
  });

  it("el hexadecimal se parte en líneas de 16 bytes con su desplazamiento", () => {
    expect(hexLines("")).toBe("");
    expect(hexLines("DE AD BE EF")).toBe("0000  DE AD BE EF");
    const bytes = Array.from({ length: 20 }, (_, i) => i.toString(16).padStart(2, "0").toUpperCase()).join(" ");
    expect(hexLines(bytes).split("\n")).toEqual([
      "0000  00 01 02 03 04 05 06 07 08 09 0A 0B 0C 0D 0E 0F",
      "0010  10 11 12 13",
    ]);
  });
});

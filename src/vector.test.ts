import { describe, expect, it } from "vitest";
import { summarizeVector } from "./components/ResultGrid";

describe("resumen de vectores en la rejilla", () => {
  const long = `[${Array.from({ length: 1536 }, (_, i) => (i % 2 ? "-0.25" : "1.5e-05")).join(",")}]`;

  it("dice las dimensiones y los primeros valores de un embedding", () => {
    expect(summarizeVector(long)).toBe("[1536 dim] 1.5e-05, -0.25, 1.5e-05, -0.25, …");
  });

  it("deja como están los valores cortos, los arreglos jsonb y los textos", () => {
    expect(summarizeVector("[1,2,3]")).toBeNull();
    expect(summarizeVector(`[${Array(40).fill("1").join(", ")}]`)).toBeNull();
    expect(summarizeVector(`{${Array(40).fill("1").join(",")}}`)).toBeNull();
    expect(summarizeVector(`[${Array(40).fill('"a"').join(",")}]`)).toBeNull();
  });
});

import { describe, expect, it } from "vitest";
import { num, summarize } from "./mongoPlan";

const int = (n: number) => ({ $numberInt: String(n) });
const long = (n: number) => ({ $numberLong: String(n) });

const indexed = {
  queryPlanner: {
    winningPlan: {
      stage: "FETCH",
      inputStage: { stage: "IXSCAN", indexName: "age_1", keyPattern: { age: int(1) }, direction: "forward" },
    },
    rejectedPlans: [{}, {}],
  },
  executionStats: {
    nReturned: int(10),
    executionTimeMillis: int(3),
    totalKeysExamined: int(10),
    totalDocsExamined: int(10),
    executionStages: {
      stage: "FETCH",
      nReturned: int(10),
      docsExamined: int(10),
      executionTimeMillisEstimate: int(1),
      inputStage: { stage: "IXSCAN", indexName: "age_1", nReturned: int(10), keysExamined: int(10), direction: "forward" },
    },
  },
};

const scan = {
  queryPlanner: {
    winningPlan: { stage: "SORT", sortPattern: { n: int(1) }, inputStage: { stage: "COLLSCAN", filter: { a: { $gt: int(1) } }, direction: "forward" } },
    rejectedPlans: [],
  },
  executionStats: { nReturned: int(2), executionTimeMillis: int(40), totalKeysExamined: int(0), totalDocsExamined: long(1000), executionStages: { stage: "SORT", nReturned: int(2), inputStage: { stage: "COLLSCAN", docsExamined: long(1000), nReturned: int(2) } } },
};

describe("num", () => {
  it("lee los números del JSON extendido canónico", () => {
    expect(num(int(5))).toBe(5);
    expect(num(long(1 << 30))).toBe(1 << 30);
    expect(num(7)).toBe(7);
    expect(num("x")).toBeNull();
    expect(num({ $numberInt: "abc" })).toBeNull();
    expect(num(null)).toBeNull();
  });
});

describe("summarize", () => {
  it("resume un plan con índice y con estadísticas de ejecución", () => {
    const s = summarize(indexed);
    expect(s.verbosity).toBe("executionStats");
    expect(s.rootStage).toBe("FETCH");
    expect(s.indexes).toEqual(["age_1"]);
    expect(s.collectionScan).toBe(false);
    expect(s.inMemorySort).toBe(false);
    expect(s.returned).toBe(10);
    expect(s.docsExamined).toBe(10);
    expect(s.examinedPerReturned).toBe(1);
    expect(s.rejectedPlans).toBe(2);
    expect(s.root?.stage).toBe("FETCH");
    expect(s.root?.children[0]).toMatchObject({ stage: "IXSCAN", keysExamined: 10, returned: 10 });
    expect(s.root?.children[0].details).toContain("index: age_1");
  });

  it("detecta el recorrido completo y la ordenación en memoria", () => {
    const s = summarize(scan);
    expect(s.collectionScan).toBe(true);
    expect(s.inMemorySort).toBe(true);
    expect(s.indexes).toEqual([]);
    expect(s.examinedPerReturned).toBe(500);
    expect(s.root?.children[0].docsExamined).toBe(1000);
  });

  it("sin estadísticas solo hay plan", () => {
    const s = summarize({ queryPlanner: indexed.queryPlanner });
    expect(s.verbosity).toBe("queryPlanner");
    expect(s.returned).toBeNull();
    expect(s.examinedPerReturned).toBeNull();
    expect(s.root?.children[0].stage).toBe("IXSCAN");
  });

  it("encuentra el plan de un aggregate dentro de $cursor", () => {
    const s = summarize({ stages: [{ $cursor: indexed }, { $group: {} }] });
    expect(s.indexes).toEqual(["age_1"]);
    expect(s.returned).toBe(10);
  });

  it("una respuesta sin plan da un resumen vacío", () => {
    expect(summarize({ ok: 1 }).root).toBeNull();
    expect(summarize(null).rootStage).toBeNull();
    expect(summarize("x").indexes).toEqual([]);
  });
});

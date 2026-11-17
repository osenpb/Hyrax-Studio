import { describe, expect, it } from "vitest";
import type { ReviewFinding } from "./api";
import { fixScript, message, RULES, ruleMeta } from "./reviewMessages";

const f = (rule: string, extra: Partial<ReviewFinding> = {}): ReviewFinding => ({
  rule,
  severity: "warning",
  schema: "public",
  table: "orders",
  objects: ["customer_id"],
  detail: null,
  fix: null,
  ...extra,
});

describe("message", () => {
  it("cada regla tiene frase, título y explicación", () => {
    for (const r of RULES) {
      const text = message(f(r.rule, { objects: ["a", "b", "c", "d", "e"], detail: "1024" }));
      expect(text.length, r.rule).toBeGreaterThan(10);
      expect(text, r.rule).not.toContain("{");
      expect(text, r.rule).toContain("orders");
      expect(r.title.length).toBeGreaterThan(5);
      expect(r.why.length).toBeGreaterThan(20);
    }
    expect(new Set(RULES.map((r) => r.rule)).size).toBe(RULES.length);
  });

  it("incluye los datos propios de cada regla", () => {
    expect(message(f("fk_without_index", { detail: "orders_customer_fkey", objects: ["customer_id", "shop_id"] }))).toContain("customer_id, shop_id");
    expect(message(f("fk_type_mismatch", { objects: ["customer_id", "integer", "customers", "id", "bigint"] }))).toContain("bigint");
    expect(message(f("redundant_index", { objects: ["a_idx", "a_b_idx"] }))).toContain("a_b_idx");
    expect(message(f("unused_index", { objects: ["old_idx"], detail: String(3 * 1024 * 1024) }))).toContain("3.0 MB");
    expect(message(f("missing_fk", { objects: ["customer_id", "customers"] }))).toContain("customers");
    expect(message(f("desconocida"))).toContain("desconocida");
  });

  it("ruleMeta encuentra las reglas conocidas", () => {
    expect(ruleMeta("no_primary_key")?.title).toMatch(/clave primaria/);
    expect(ruleMeta("nada")).toBeUndefined();
  });
});

describe("fixScript", () => {
  it("junta solo las correcciones que existen, con su explicación como comentario", () => {
    const script = fixScript([
      f("fk_without_index", { objects: ["customer_id"], detail: "x", fix: 'CREATE INDEX ON "public"."orders" ("customer_id");' }),
      f("no_primary_key"),
      f("duplicate_index", { objects: ["a", "b"], fix: 'DROP INDEX "public"."b";' }),
    ]);
    expect(script).toContain('CREATE INDEX ON "public"."orders"');
    expect(script).toContain('DROP INDEX "public"."b";');
    expect(script.match(/^-- /gm)!.length).toBe(3);
    expect(script).not.toContain("clave primaria");
  });
  it("no repite una sentencia que sugieren dos reglas", () => {
    const drop = 'DROP INDEX IF EXISTS "public"."a";';
    const script = fixScript([f("duplicate_index", { objects: ["a", "b"], fix: drop }), f("unused_index", { objects: ["a"], fix: drop })]);
    expect(script.split(drop).length - 1).toBe(1);
  });
  it("sin correcciones no hay script", () => {
    expect(fixScript([f("no_primary_key")])).toBe("");
  });
});

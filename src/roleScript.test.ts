import { describe, expect, it } from "vitest";
import { readOnlyRoleScript } from "./roleScript";

describe("usuario limitado a unos schemas", () => {
  it("escribe el SQL con los nombres entre comillas y sin ninguna contraseña real", () => {
    const sql = readOnlyRoleScript("erp", 'ai"x', ["public", "kerp hr", "o'dd"]);
    expect(sql).toContain('CREATE ROLE "ai""x" LOGIN PASSWORD \'CHANGE_THIS_PASSWORD\' NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT;');
    expect(sql).toContain('GRANT SELECT ON ALL TABLES IN SCHEMA "public", "kerp hr", "o\'dd" TO "ai""x";');
    expect(sql).toContain("default_transaction_read_only = on");
    expect(sql).not.toMatch(/GRANT (INSERT|UPDATE|DELETE|ALL PRIVILEGES)/);
  });

  it("un nombre con salto de línea no se escapa del comentario", () => {
    const sql = readOnlyRoleScript("erp", "ai", ["a\nDROP TABLE x"]);
    expect(sql.split("\n")[0]).toContain("DROP TABLE x");
    expect(sql.split("\n")[0].startsWith("--")).toBe(true);
  });
});

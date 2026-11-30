import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import { invoke } from "@tauri-apps/api/core";
import { categoryOf, ENGINES, engineCan, enginesOf, engineSpec, loadEngineCatalog, setEngineCatalog } from "./engines";

describe("registro de motores", () => {
  beforeEach(() => {
    setEngineCatalog([]);
    vi.mocked(invoke).mockReset();
  });

  it("cada motor está en una sola categoría y los perfiles viejos son PostgreSQL", () => {
    expect(ENGINES.map((e) => e.id)).toEqual(["postgres", "mongodb", "sqlite", "redis"]);
    expect(categoryOf("postgres")).toBe("relational");
    expect(categoryOf("sqlite")).toBe("relational");
    expect(enginesOf("relational").map((e) => e.id)).toEqual(["postgres", "sqlite"]);
    expect(categoryOf("mongodb")).toBe("document");
    expect(engineSpec(undefined).id).toBe("postgres");
    expect(enginesOf("document").map((e) => e.id)).toEqual(["mongodb"]);
    expect(categoryOf("redis")).toBe("keyvalue");
    expect(enginesOf("keyvalue").map((e) => e.id)).toEqual(["redis"]);
  });

  it("los valores por omisión de cada motor son los de su formulario", () => {
    expect(engineSpec("postgres")).toMatchObject({ defaultPort: 5432, defaultDatabase: "postgres", defaultUser: "postgres" });
    expect(engineSpec("mongodb")).toMatchObject({ defaultPort: 27017, defaultDatabase: "", defaultUser: "" });
    // SQLite es un archivo: sin puerto, y es el único motor que lo declara.
    expect(engineSpec("sqlite")).toMatchObject({ defaultPort: 0, fileBased: true });
    expect(ENGINES.filter((e) => e.fileBased).map((e) => e.id)).toEqual(["sqlite"]);
    expect(engineSpec("redis")).toMatchObject({ defaultPort: 6379, defaultUser: "" });
  });

  it("sin catálogo no se promete ninguna capacidad", () => {
    expect(engineCan("postgres", "ssh_tunnel")).toBe(false);
  });

  it("las capacidades salen del catálogo del backend", async () => {
    vi.mocked(invoke).mockResolvedValue([
      { id: "postgres", category: "relational", capabilities: ["sql", "ssh_tunnel"] },
      { id: "mongodb", category: "document", capabilities: ["shell"] },
    ]);
    await loadEngineCatalog();
    expect(invoke).toHaveBeenCalledWith("engine_catalog");
    expect(engineCan("postgres", "ssh_tunnel")).toBe(true);
    expect(engineCan("mongodb", "ssh_tunnel")).toBe(false);
    expect(engineCan("mongodb", "shell")).toBe(true);
    // Un perfil sin motor se trata como PostgreSQL.
    expect(engineCan(undefined, "sql")).toBe(true);
  });

  it("si el backend falla, el catálogo queda vacío en vez de romper la aplicación", async () => {
    setEngineCatalog([{ id: "postgres", category: "relational", capabilities: ["sql"] }]);
    vi.mocked(invoke).mockRejectedValue(new Error("sin backend"));
    await loadEngineCatalog();
    expect(engineCan("postgres", "sql")).toBe(false);
  });
});

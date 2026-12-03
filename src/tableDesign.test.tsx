// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import TableDesigner from "./components/TableDesigner";
import { alterSql, columnFrom, createSql, designProblem, emptyColumn, type Design } from "./tableDesign";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async () => [
    { name: "id", dataType: "bigint", nullable: false, default: null, isPrimaryKey: true },
    { name: "note", dataType: "text", nullable: true, default: null, isPrimaryKey: false },
  ]),
}));

afterEach(cleanup);

const base = (over: Partial<Design>): Design => ({ schema: "public", table: "orders", columns: [], indexes: [], foreignKeys: [], ...over });

describe("diseñador de tablas", () => {
  it("genera la tabla nueva con su clave, índices y claves foráneas", () => {
    const design = base({
      columns: [
        { ...emptyColumn(), name: "id", type: "bigserial", notNull: true, primary: true },
        { ...emptyColumn(), name: "Customer Id", type: "bigint", def: "0" },
      ],
      indexes: [{ columns: "Customer Id, id", unique: true }],
      foreignKeys: [{ columns: "Customer Id", refTable: "sales.customers", refColumns: "id", onDelete: "CASCADE" }],
    });
    expect(createSql(design)).toBe(
      [
        'CREATE TABLE "public"."orders" (',
        '  "id" bigserial NOT NULL,',
        '  "Customer Id" bigint DEFAULT 0,',
        '  PRIMARY KEY ("id")',
        ");",
        'CREATE UNIQUE INDEX ON "public"."orders" ("Customer Id", "id");',
        'ALTER TABLE "public"."orders" ADD FOREIGN KEY ("Customer Id") REFERENCES "sales"."customers" ("id") ON DELETE CASCADE;',
      ].join("\n"),
    );
  });

  it("solo escribe lo que cambia en una tabla que existe", () => {
    const id = columnFrom({ name: "id", dataType: "bigint", nullable: false, default: "nextval('s')", isPrimaryKey: true });
    const note = columnFrom({ name: "note", dataType: "text", nullable: true, default: null, isPrimaryKey: false });
    const old = columnFrom({ name: "old", dataType: "text", nullable: true, default: "'x'", isPrimaryKey: false });
    expect(alterSql("orders", base({ columns: [id, note, old] }))).toBe("");
    const changed = base({
      table: "sales",
      columns: [id, { ...note, name: "comment", type: "varchar(80)", notNull: true, def: "''" }, { ...old, dropped: true }, { ...emptyColumn(), name: "total", type: "numeric(12,2)" }],
    });
    const t = '"public"."sales"';
    expect(alterSql("orders", changed).split("\n")).toEqual([
      'ALTER TABLE "public"."orders" RENAME TO "sales";',
      `ALTER TABLE ${t} DROP COLUMN "old";`,
      `ALTER TABLE ${t} RENAME COLUMN "note" TO "comment";`,
      `ALTER TABLE ${t} ALTER COLUMN "comment" TYPE varchar(80) USING "comment"::varchar(80);`,
      `ALTER TABLE ${t} ALTER COLUMN "comment" SET NOT NULL;`,
      `ALTER TABLE ${t} ALTER COLUMN "comment" SET DEFAULT '';`,
      `ALTER TABLE ${t} ADD COLUMN "total" numeric(12,2);`,
    ]);
  });

  it("si cambian a la vez el tipo y el valor por omisión, el antiguo se quita antes", () => {
    const code = columnFrom({ name: "code", dataType: "text", nullable: true, default: "'7'::text", isPrimaryKey: false });
    const t = 'ALTER TABLE "public"."orders" ALTER COLUMN "code"';
    expect(alterSql("orders", base({ columns: [{ ...code, type: "integer", def: "0" }] })).split("\n")).toEqual([
      `${t} DROP DEFAULT;`,
      `${t} TYPE integer USING "code"::integer;`,
      `${t} SET DEFAULT 0;`,
    ]);
    expect(alterSql("orders", base({ columns: [{ ...code, type: "integer", def: "" }] })).split("\n")).toEqual([
      `${t} DROP DEFAULT;`,
      `${t} TYPE integer USING "code"::integer;`,
    ]);
  });

  it("dice lo que falta antes de generar nada", () => {
    expect(designProblem(base({ table: " " }))).toBe("Falta el nombre de la tabla.");
    expect(designProblem(base({ columns: [emptyColumn()] }))).toBe("Cada columna necesita nombre y tipo.");
    const twice = { ...emptyColumn(), name: "a" };
    expect(designProblem(base({ columns: [twice, twice] }))).toBe("Hay columnas con el mismo nombre.");
  });

  it("en la ventana, el SQL se lleva al editor sin ejecutar nada", async () => {
    const user = userEvent.setup();
    const opened = vi.fn();
    render(<TableDesigner connId="p1::erp" schema="public" table="orders" onOpenSql={opened} onClose={() => undefined} />);
    expect(await screen.findByText("Sin cambios.")).toBeTruthy();
    const open = screen.getByRole("button", { name: "Abrir en el editor SQL" }) as HTMLButtonElement;
    expect(open.disabled).toBe(true);
    expect((screen.getByLabelText("PK 2") as HTMLInputElement).disabled).toBe(true);
    await user.click(screen.getByRole("button", { name: "Columna" }));
    await user.type(screen.getByLabelText("Nombre de la columna 3"), "total");
    await user.click(open);
    expect(opened).toHaveBeenCalledWith('ALTER TABLE "public"."orders" ADD COLUMN "total" text;');
  });
});

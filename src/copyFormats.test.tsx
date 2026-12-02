// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";
import ResultGrid from "./components/ResultGrid";
import { toInList, toInsert, toMarkdown } from "./copyFormats";

afterEach(cleanup);

describe("copiar filas en otros formatos", () => {
  it("el INSERT escapa comillas y solo deja sin ellas los números de columnas numéricas", () => {
    expect(toInsert(["id", "na\"me", "code"], [["7", "O'Brien", "007"], ["8", null, "12"]], '"public"."t"', { id: "bigint", code: "text" })).toBe(
      "INSERT INTO \"public\".\"t\" (\"id\", \"na\"\"me\", \"code\") VALUES\n  (7, 'O''Brien', '007'),\n  (8, NULL, '12');",
    );
    expect(toInsert(["id"], [["1"]])).toBe("INSERT INTO tabla (\"id\") VALUES\n  ('1');");
  });

  it("la lista IN quita repetidos y NULL", () => {
    expect(toInList(["1", "2", "1", null], "integer")).toBe("(1, 2)");
    expect(toInList(["a'b"])).toBe("('a''b')");
    expect(toInList([null])).toBe("");
  });

  it("la tabla Markdown no se rompe con barras ni saltos de línea", () => {
    expect(toMarkdown(["a"], [["x|y\nz"], [null]])).toBe("| a |\n| --- |\n| x\\|y<br>z |\n| NULL |");
  });

  it("con filas elegidas, IN usa la columna de la celda marcada", async () => {
    const user = userEvent.setup();
    const result = {
      columns: ["id", "name"],
      rows: [["1", "a"], ["2", "b"]],
      totalRows: 2,
      truncated: false,
      totalIsLowerBound: false,
      affected: null,
    };
    render(<ResultGrid result={result} />);
    await user.click(screen.getByText("1", { selector: "td.rownum" }));
    const button = screen.getByRole("button", { name: "IN (…)" }) as HTMLButtonElement;
    expect(button.disabled).toBe(true);
    await user.click(screen.getByText("b", { selector: "td" }));
    expect(button.disabled).toBe(false);
    await user.click(button);
    expect(await navigator.clipboard.readText()).toBe("('a')");
  });
});

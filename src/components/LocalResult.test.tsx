// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";
import { localRows } from "../localRows";
import LocalResult from "./LocalResult";

afterEach(cleanup);

const result = {
  columns: ["id", "name", "id"],
  rows: [
    ["10", "beta", "1"],
    ["9", null, "2"],
    ["900719925474099312", "Alfa", "3"],
  ] as (string | null)[][],
  totalRows: 3,
  truncated: false,
  totalIsLowerBound: false,
  affected: null,
};

const column = (n: number) =>
  Array.from(document.querySelectorAll("tbody tr")).map((r) => r.querySelectorAll("td")[n + 1]?.textContent);

describe("orden y filtros de un resultado ya cargado", () => {
  it("ordena números largos como números y deja los NULL como PostgreSQL", () => {
    const by = (key: string, descending: boolean) =>
      localRows(result.columns, result.rows, {}, [{ column: key, descending }]).map((r) => r[2]);
    expect(by("id", false)).toEqual(["2", "1", "3"]);
    expect(by("name", false)).toEqual(["3", "1", "2"]);
    expect(by("name", true)).toEqual(["2", "1", "3"]);
  });

  it("filtra con la sintaxis de las tablas sin tocar las filas originales", () => {
    const only = (filters: Record<string, string>) => localRows(result.columns, result.rows, filters, []).map((r) => r[2]);
    expect(only({ id: ">9" })).toEqual(["1", "3"]);
    expect(only({ name: "null" })).toEqual(["2"]);
    expect(only({ name: "alf" })).toEqual(["3"]);
    expect(only({ "id#2": "=2" })).toEqual(["2"]);
    expect(result.rows[0][0]).toBe("10");
  });

  it("la cabecera ordena, el filtro reduce las filas y se puede quitar todo", async () => {
    const user = userEvent.setup();
    render(<LocalResult result={result} />);
    await user.click(screen.getByRole("columnheader", { name: /^name/ }));
    expect(column(1)).toEqual(["Alfa", "beta", "NULL"]);
    await user.type(screen.getByLabelText("Filtrar name"), "bet");
    expect(column(1)).toEqual(["beta"]);
    expect(screen.getByRole("status").textContent).toContain("1 de 3 filas cargadas");
    await user.click(screen.getByRole("button", { name: "Quitar orden y filtros" }));
    expect(column(1)).toEqual(["beta", "NULL", "Alfa"]);
    expect(screen.queryByRole("status")).toBeNull();
  });
});

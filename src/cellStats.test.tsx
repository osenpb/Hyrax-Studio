// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";
import { cellStats } from "./cellStats";
import ResultGrid from "./components/ResultGrid";

afterEach(cleanup);

const result = {
  columns: ["id", "amount"],
  rows: [["1", "0.10"], ["2", "0.20"], ["3", null]] as (string | null)[][],
  totalRows: 3,
  truncated: false,
  totalIsLowerBound: false,
  affected: null,
};
const cell = (row: number, col: number) => document.querySelectorAll("tbody tr")[row].querySelectorAll("td")[col + 1];
const bar = () => document.querySelector(".range-bar")?.textContent ?? "";

describe("estadísticas de las celdas elegidas", () => {
  it("suma los decimales de forma exacta y redondea el promedio", () => {
    expect(cellStats(["0.10", "0.20", null])).toEqual({
      cells: 3,
      nulls: 1,
      numbers: { sum: "0.3", avg: "0.15", min: "0.1", max: "0.2" },
    });
    expect(cellStats(["1", "1", "0"]).numbers?.avg).toBe("0.6667");
    expect(cellStats(["-1", "-1", "0"]).numbers?.avg).toBe("-0.6667");
    expect(cellStats(["9007199254740993", "1"]).numbers?.sum).toBe("9007199254740994");
    expect(cellStats(["1e3", "5"]).numbers?.sum).toBe("1005");
    expect(cellStats(["1", "dos"]).numbers).toBeNull();
  });

  it("Mayús+clic marca un bloque, lo resume y Ctrl+C copia solo las celdas", async () => {
    const user = userEvent.setup();
    render(<ResultGrid result={result} />);
    await user.click(cell(0, 1));
    expect(bar()).toBe("");
    await user.keyboard("{Shift>}");
    await user.click(cell(2, 1));
    await user.keyboard("{/Shift}");
    expect(bar()).toContain("3 celdas");
    expect(bar()).toContain("1 NULL");
    expect(bar()).toContain("Suma 0.3");
    expect(document.querySelectorAll("td.ranged")).toHaveLength(3);
    fireEvent.keyDown(document.querySelector(".grid-wrap")!, { key: "c", ctrlKey: true });
    expect(await navigator.clipboard.readText()).toBe("0.10\n0.20\n");
    await user.click(screen.getByRole("button", { name: "IN (…)" }));
    expect(await navigator.clipboard.readText()).toBe("('0.10', '0.20')");
    await user.click(screen.getByRole("button", { name: "Quitar selección" }));
    expect(bar()).toBe("");
  });

  it("arrastrar de una celda a otra marca el bloque", () => {
    render(<ResultGrid result={result} />);
    fireEvent.mouseDown(cell(0, 0), { button: 0 });
    fireEvent.mouseEnter(cell(1, 1), { buttons: 1 });
    fireEvent.mouseUp(cell(1, 1));
    expect(bar()).toContain("4 celdas");
    // Pasar por encima sin el botón pulsado no cambia el bloque.
    fireEvent.mouseEnter(cell(2, 1), { buttons: 0 });
    expect(bar()).toContain("4 celdas");
  });
});

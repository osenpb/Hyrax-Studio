// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ResultSet } from "./api";
import { chartPoints, defaultColumns, formatTick, niceTicks, numericColumns } from "./chart";
import ChartDialog from "./components/ChartDialog";

const result = (rows: (string | null)[][], columns = ["id", "ciudad", "total"]): ResultSet => ({
  columns,
  rows,
  totalRows: rows.length,
  truncated: false,
  totalIsLowerBound: false,
  affected: null,
});
const sales = result([["1", "Lima", "120.5"], ["2", "Cusco", null], ["3", "Piura", "-30"]]);

afterEach(cleanup);

describe("datos del gráfico", () => {
  it("elige una columna de texto para las etiquetas y la última numérica para los valores", () => {
    expect(numericColumns(sales)).toEqual([0, 2]);
    expect(defaultColumns(sales)).toEqual({ x: 1, y: 2 });
    expect(defaultColumns(result([["a", "b", "c"]]))).toBeNull();
    expect(defaultColumns(result([]))).toBeNull();
  });

  it("conserva los NULL, y corta las filas que no se podrían leer", () => {
    expect(chartPoints(sales, 1, 2, "bar").points.map((p) => p.value)).toEqual([120.5, null, -30]);
    const many = result(Array.from({ length: 80 }, (_, i) => [String(i), "x", "1"]));
    expect(chartPoints(many, 1, 2, "bar")).toMatchObject({ left: 30 });
    expect(chartPoints(many, 1, 2, "line")).toMatchObject({ left: 0 });
  });

  it("el eje usa marcas redondas que cubren los datos", () => {
    expect(niceTicks(0, 97)).toEqual([0, 25, 50, 75, 100]);
    expect(niceTicks(-30, 120.5)).toEqual([-50, 0, 50, 100, 150]);
    expect(niceTicks(0, 0)).toEqual([0, 1]);
    expect(niceTicks(5, 5)[0]).toBe(0);
    expect(niceTicks(0.1, 0.3)).toContain(0.3);
    expect([formatTick(12500), formatTick(3_000_000), formatTick(0.25)]).toEqual(["12.5k", "3M", "0.25"]);
  });
});

describe("diálogo del gráfico", () => {
  it("dibuja barras con el detalle al pasar por cada una y cambia a línea", () => {
    const close = vi.fn();
    render(<ChartDialog result={sales} onClose={close} />);
    expect(screen.getByText("total por ciudad")).toBeTruthy();
    expect(document.querySelectorAll(".chart-mark")).toHaveLength(2);
    fireEvent.pointerEnter(screen.getByLabelText("Lima: 120.5"));
    expect(document.querySelector(".chart-readout")!.textContent).toContain("120.5");
    fireEvent.click(screen.getByRole("button", { name: "Línea" }));
    expect(screen.getByRole("img", { name: "Gráfico de línea" })).toBeTruthy();
    // El NULL parte la línea en dos tramos.
    expect(document.querySelector(".chart-line")!.getAttribute("d")!.match(/M/g)).toHaveLength(2);
    fireEvent.click(screen.getByRole("button", { name: "Cerrar" }));
    expect(close).toHaveBeenCalled();
  });
});

import { useState } from "react";
import type { ResultSet } from "../api";
import { chartPoints, defaultColumns, formatTick, niceTicks, numericColumns, type ChartKind, type ChartPoint } from "../chart";
import { t } from "../i18n";

const WIDTH = 760;
const BAR_ROW = 24;
const BAR_THICK = 16;
const LABEL_W = 170;
const LINE_H = 320;
const PAD = { left: 56, right: 16, top: 12, bottom: 28 };

const short = (text: string, max = 24) => (text.length > max ? `${text.slice(0, max - 1)}…` : text);

/** Barra con el extremo del dato redondeado y el de la base recto. */
function barPath(from: number, to: number, y: number): string {
  const r = Math.min(4, Math.abs(to - from));
  const dir = to >= from ? 1 : -1;
  const end = to - dir * r;
  const sweep = dir > 0 ? 1 : 0;
  return `M${from} ${y}H${end}A${r} ${r} 0 0 ${sweep} ${to} ${y + r}V${y + BAR_THICK - r}A${r} ${r} 0 0 ${sweep} ${end} ${y + BAR_THICK}H${from}Z`;
}

function Bars({ points, onHover, active }: { points: ChartPoint[]; active: number | null; onHover: (i: number | null) => void }) {
  const values = points.flatMap((p) => (p.value === null ? [] : [p.value]));
  const ticks = niceTicks(Math.min(0, ...values), Math.max(0, ...values));
  const [lo, hi] = [ticks[0], ticks[ticks.length - 1]];
  const x = (v: number) => LABEL_W + ((v - lo) / (hi - lo)) * (WIDTH - LABEL_W - 24);
  const height = points.length * BAR_ROW + PAD.bottom;
  return (
    <svg viewBox={`0 0 ${WIDTH} ${height}`} role="img" aria-label={t("Gráfico de barras")}>
      {ticks.map((v) => (
        <g key={v}>
          <line className={v === 0 ? "chart-base" : "chart-grid"} x1={x(v)} x2={x(v)} y1={0} y2={height - PAD.bottom} />
          <text className="chart-tick" x={x(v)} y={height - 10} textAnchor="middle">
            {formatTick(v)}
          </text>
        </g>
      ))}
      {points.map((p, i) => (
        <g key={i} className={"chart-row" + (active === i ? " active" : "")} tabIndex={0} aria-label={`${p.label}: ${p.raw ?? "NULL"}`}
          onPointerEnter={() => onHover(i)} onPointerLeave={() => onHover(null)} onFocus={() => onHover(i)} onBlur={() => onHover(null)}>
          <rect className="chart-hit" x={0} y={i * BAR_ROW} width={WIDTH} height={BAR_ROW} />
          <text className="chart-label" x={LABEL_W - 8} y={i * BAR_ROW + 16} textAnchor="end">
            {short(p.label)}
          </text>
          {p.value !== null && p.value !== 0 && <path className="chart-mark" d={barPath(x(0), x(p.value), i * BAR_ROW + (BAR_ROW - BAR_THICK) / 2)} />}
          {p.value === null && (
            <text className="chart-tick" x={x(0) + 6} y={i * BAR_ROW + 16}>
              NULL
            </text>
          )}
        </g>
      ))}
    </svg>
  );
}

function Line({ points, onHover, active }: { points: ChartPoint[]; active: number | null; onHover: (i: number | null) => void }) {
  const values = points.flatMap((p) => (p.value === null ? [] : [p.value]));
  const ticks = niceTicks(Math.min(...values), Math.max(...values));
  const [lo, hi] = [ticks[0], ticks[ticks.length - 1]];
  const inner = WIDTH - PAD.left - PAD.right;
  const x = (i: number) => PAD.left + (points.length === 1 ? inner / 2 : (i / (points.length - 1)) * inner);
  const y = (v: number) => PAD.top + (1 - (v - lo) / (hi - lo)) * (LINE_H - PAD.top - PAD.bottom);
  // Un NULL corta la línea: no se inventa el tramo que falta.
  let path = "";
  let pen = false;
  points.forEach((p, i) => {
    if (p.value === null) pen = false;
    else {
      path += `${pen ? "L" : "M"}${x(i)} ${y(p.value)}`;
      pen = true;
    }
  });
  const move = (e: React.PointerEvent<SVGSVGElement>) => {
    const box = e.currentTarget.getBoundingClientRect();
    if (!box.width) return;
    const at = ((e.clientX - box.left) / box.width) * WIDTH;
    onHover(Math.max(0, Math.min(points.length - 1, Math.round(((at - PAD.left) / inner) * (points.length - 1)))));
  };
  const marked = points.flatMap((p, i) => {
    const alone = p.value !== null && (points[i - 1]?.value ?? null) === null && (points[i + 1]?.value ?? null) === null;
    return p.value !== null && (alone || points.length <= 40 || active === i) ? [i] : [];
  });
  const labels = [...new Set([0, Math.floor((points.length - 1) / 2), points.length - 1])];
  return (
    <svg viewBox={`0 0 ${WIDTH} ${LINE_H}`} role="img" aria-label={t("Gráfico de línea")} onPointerMove={move} onPointerLeave={() => onHover(null)}>
      {ticks.map((v) => (
        <g key={v}>
          <line className="chart-grid" x1={PAD.left} x2={WIDTH - PAD.right} y1={y(v)} y2={y(v)} />
          <text className="chart-tick" x={PAD.left - 8} y={y(v) + 4} textAnchor="end">
            {formatTick(v)}
          </text>
        </g>
      ))}
      {labels.map((i) => (
        <text key={i} className="chart-tick" x={x(i)} y={LINE_H - 8} textAnchor={points.length === 1 ? "middle" : i === 0 ? "start" : i === points.length - 1 ? "end" : "middle"}>
          {short(points[i].label, 20)}
        </text>
      ))}
      {active !== null && <line className="chart-cross" x1={x(active)} x2={x(active)} y1={PAD.top} y2={LINE_H - PAD.bottom} />}
      <path className="chart-line" d={path} />
      {marked.map((i) => (
        <circle key={i} className="chart-dot" cx={x(i)} cy={y(points[i].value!)} r={4} />
      ))}
    </svg>
  );
}

/** Barras o línea con las filas cargadas de un resultado. La vista de tabla es la propia rejilla de detrás. */
export default function ChartDialog({ result, onClose }: { result: ResultSet; onClose: () => void }) {
  const initial = defaultColumns(result) ?? { x: 0, y: 0 };
  const numeric = numericColumns(result);
  const [kind, setKind] = useState<ChartKind>("bar");
  const [x, setX] = useState(initial.x);
  const [y, setY] = useState(initial.y);
  const [active, setActive] = useState<number | null>(null);
  const { points, left } = chartPoints(result, x, y, kind);
  const hovered = active === null ? null : points[active];
  const hasValues = points.some((p) => p.value !== null);

  return (
    <div className="modal-backdrop" onMouseDown={onClose}>
      <div className="modal chart-dialog" role="dialog" aria-label={t("Gráfico")} onMouseDown={(e) => e.stopPropagation()} onKeyDown={(e) => e.key === "Escape" && onClose()}>
        <div className="chart-controls">
          <div className="segmented small-seg">
            {(["bar", "line"] as const).map((k) => (
              <button key={k} type="button" className={kind === k ? "active" : ""} onClick={() => { setKind(k); setActive(null); }}>
                {k === "bar" ? t("Barras") : t("Línea")}
              </button>
            ))}
          </div>
          <label>
            <span>{t("Etiquetas")}</span>
            <select aria-label={t("Columna de etiquetas")} value={x} onChange={(e) => setX(Number(e.target.value))}>
              {result.columns.map((c, i) => (
                <option key={i} value={i}>{c}</option>
              ))}
            </select>
          </label>
          <label>
            <span>{t("Valores")}</span>
            <select aria-label={t("Columna de valores")} value={y} onChange={(e) => setY(Number(e.target.value))}>
              {numeric.map((i) => (
                <option key={i} value={i}>{result.columns[i]}</option>
              ))}
            </select>
          </label>
          <span className="spacer" />
          <button type="button" autoFocus onClick={onClose}>{t("Cerrar")}</button>
        </div>
        <strong>{t("{y} por {x}", { y: result.columns[y], x: result.columns[x] })}</strong>
        <div className="chart-readout" aria-live="polite">
          {hovered ? <><strong>{hovered.raw ?? "NULL"}</strong> <span className="muted">{hovered.label}</span></> : <span className="muted">{t("Pasa el ratón por el gráfico para ver cada valor.")}</span>}
        </div>
        <div className="chart-plot">
          {!hasValues ? <div className="muted">{t("No hay valores que dibujar.")}</div> : kind === "bar" ? <Bars points={points} active={active} onHover={setActive} /> : <Line points={points} active={active} onHover={setActive} />}
        </div>
        {(left > 0 || result.truncated) && (
          <div className="muted">{t("Se dibujan las primeras {n} filas, en el orden del resultado. Agrupa u ordena en la consulta para ver otra cosa.", { n: points.length })}</div>
        )}
      </div>
    </div>
  );
}

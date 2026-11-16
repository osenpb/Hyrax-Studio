// Lectura del resultado de `explain` de MongoDB (JSON extendido canónico) como un árbol de etapas con un resumen.

type Obj = Record<string, unknown>;

const isObj = (v: unknown): v is Obj => typeof v === "object" && v !== null && !Array.isArray(v);

/** Número desde un valor del JSON extendido canónico (`{"$numberInt":"5"}`, `{"$numberLong":"5"}`, `5`). */
export function num(v: unknown): number | null {
  if (typeof v === "number") return v;
  if (isObj(v)) {
    const inner = v.$numberInt ?? v.$numberLong ?? v.$numberDouble ?? v.$numberDecimal;
    if (typeof inner === "string" && inner !== "" && Number.isFinite(Number(inner))) return Number(inner);
  }
  return null;
}

export interface PlanNode {
  stage: string;
  /** Detalles propios de la etapa: índice usado, dirección, filtro… */
  details: string[];
  keysExamined: number | null;
  docsExamined: number | null;
  returned: number | null;
  millis: number | null;
  children: PlanNode[];
}

export interface PlanSummary {
  verbosity: string | null;
  /** Etapa raíz del plan ganador. */
  rootStage: string | null;
  /** Nombres de los índices que usa el plan. */
  indexes: string[];
  collectionScan: boolean;
  returned: number | null;
  keysExamined: number | null;
  docsExamined: number | null;
  millis: number | null;
  /** Documentos examinados por cada documento devuelto (1 es lo ideal). */
  examinedPerReturned: number | null;
  /** El plan ordena en memoria (hay una etapa SORT). */
  inMemorySort: boolean;
  rejectedPlans: number;
  root: PlanNode | null;
}

const text = (v: unknown): string => (isObj(v) || Array.isArray(v) ? JSON.stringify(v) : String(v));

function nodeOf(stage: unknown): PlanNode | null {
  if (!isObj(stage) || typeof stage.stage !== "string") return null;
  const details: string[] = [];
  if (typeof stage.indexName === "string") details.push(`index: ${stage.indexName}`);
  if (isObj(stage.keyPattern)) details.push(`keys: ${text(stage.keyPattern)}`);
  if (typeof stage.direction === "string") details.push(`direction: ${stage.direction}`);
  if (isObj(stage.filter)) details.push(`filter: ${text(stage.filter)}`);
  if (isObj(stage.sortPattern)) details.push(`sort: ${text(stage.sortPattern)}`);
  if (isObj(stage.indexBounds)) details.push(`bounds: ${text(stage.indexBounds)}`);
  if (isObj(stage.transformBy)) details.push(`fields: ${text(stage.transformBy)}`);
  const children: PlanNode[] = [];
  const single = nodeOf(stage.inputStage);
  if (single) children.push(single);
  if (Array.isArray(stage.inputStages)) {
    for (const s of stage.inputStages) {
      const child = nodeOf(s);
      if (child) children.push(child);
    }
  }
  return {
    stage: stage.stage,
    details,
    keysExamined: num(stage.keysExamined) ?? num(stage.totalKeysExamined),
    docsExamined: num(stage.docsExamined) ?? num(stage.totalDocsExamined),
    returned: num(stage.nReturned),
    millis: num(stage.executionTimeMillisEstimate),
    children,
  };
}

/** Busca el bloque con `queryPlanner`: en la raíz (find) o en la primera etapa `$cursor` (aggregate). */
function plannerBlock(explain: Obj): Obj | null {
  if (isObj(explain.queryPlanner)) return explain;
  if (Array.isArray(explain.stages)) {
    for (const s of explain.stages) {
      if (isObj(s) && isObj(s.$cursor) && isObj(s.$cursor.queryPlanner)) return s.$cursor;
    }
  }
  return null;
}

function collect(node: PlanNode | null, out: PlanNode[] = []): PlanNode[] {
  if (node) {
    out.push(node);
    node.children.forEach((c) => collect(c, out));
  }
  return out;
}

export function summarize(explain: unknown): PlanSummary {
  const empty: PlanSummary = {
    verbosity: null,
    rootStage: null,
    indexes: [],
    collectionScan: false,
    returned: null,
    keysExamined: null,
    docsExamined: null,
    millis: null,
    examinedPerReturned: null,
    inMemorySort: false,
    rejectedPlans: 0,
    root: null,
  };
  if (!isObj(explain)) return empty;
  const block = plannerBlock(explain);
  if (!block) return empty;
  const planner = block.queryPlanner as Obj;
  const winning = isObj(planner.winningPlan) ? planner.winningPlan : null;
  const stats = isObj(block.executionStats) ? block.executionStats : null;
  // Con estadísticas de ejecución se usa su árbol, que además trae los contadores por etapa.
  const root = nodeOf(stats && isObj(stats.executionStages) ? stats.executionStages : winning);
  const nodes = collect(nodeOf(winning));
  const indexes = [...new Set(nodes.map((n) => n.details.find((d) => d.startsWith("index: "))?.slice(7)).filter((x): x is string => !!x))];
  const returned = stats ? num(stats.nReturned) : null;
  const docsExamined = stats ? num(stats.totalDocsExamined) : null;
  return {
    verbosity: stats ? "executionStats" : "queryPlanner",
    rootStage: winning && typeof winning.stage === "string" ? winning.stage : null,
    indexes,
    collectionScan: nodes.some((n) => n.stage === "COLLSCAN"),
    returned,
    keysExamined: stats ? num(stats.totalKeysExamined) : null,
    docsExamined,
    millis: stats ? num(stats.executionTimeMillis) : null,
    examinedPerReturned: returned !== null && docsExamined !== null && returned > 0 ? docsExamined / returned : null,
    // Una ordenación respaldada por un índice no tiene etapa SORT: si aparece, el servidor ordena en memoria.
    inMemorySort: nodes.some((n) => n.stage === "SORT"),
    rejectedPlans: Array.isArray(planner.rejectedPlans) ? planner.rejectedPlans.length : 0,
    root,
  };
}

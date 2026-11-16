import { useEffect, useMemo, useState } from "react";
import { api, errorText } from "../api";
import { count } from "../format";
import { summarize, type PlanNode } from "../mongoPlan";
import Icon from "./Icon";
import JsonTree from "./JsonTree";
import { t } from "../i18n";

interface Props {
  profileId: string;
  database: string;
  collection: string;
  /** Consulta aplicada en la vista de documentos (JSON). */
  filter: string;
  sort: string;
  projection: string;
}

type Level = "queryPlanner" | "executionStats";

function Node({ node, depth }: { node: PlanNode; depth: number }) {
  const slow = node.stage === "COLLSCAN" || node.stage === "SORT";
  return (
    <div className="plan-node" style={{ marginLeft: depth ? 18 : 0 }}>
      <div className="plan-head">
        <strong className={slow ? "plan-warn" : ""}>{node.stage}</strong>
        {node.returned !== null && <span className="chip chip-plain">{t("devueltos {n}", { n: count(node.returned) })}</span>}
        {node.keysExamined !== null && <span className="chip chip-plain">{t("claves {n}", { n: count(node.keysExamined) })}</span>}
        {node.docsExamined !== null && <span className="chip chip-plain">{t("documentos {n}", { n: count(node.docsExamined) })}</span>}
      </div>
      {node.details.map((d) => (
        <div key={d} className="plan-detail muted">
          {d}
        </div>
      ))}
      {node.children.map((c, i) => (
        <Node key={i} node={c} depth={depth + 1} />
      ))}
    </div>
  );
}

/** Plan de ejecución de la consulta aplicada: etapas, índices usados y qué tan eficiente es. */
export default function MongoExplainView({ profileId, database, collection, filter, sort, projection }: Props) {
  const [level, setLevel] = useState<Level>("executionStats");
  const [doc, setDoc] = useState<unknown>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [raw, setRaw] = useState(false);
  const [reload, setReload] = useState(0);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError(null);
    api
      .mongoExplainFind(profileId, database, collection, filter, sort, projection, level)
      .then((json) => !cancelled && setDoc(JSON.parse(json)))
      .catch((e) => !cancelled && setError(errorText(e)))
      .finally(() => !cancelled && setLoading(false));
    return () => {
      cancelled = true;
    };
  }, [profileId, database, collection, filter, sort, projection, level, reload]);

  const plan = useMemo(() => summarize(doc), [doc]);
  const ratio = plan.examinedPerReturned;

  return (
    <div className="mongo-section">
      <div className="toolbar wrap">
        <span className="muted">
          {t("Plan de la consulta aplicada en {name}", { name: `${database}.${collection}` })}
          {filter && <code className="plan-query"> {filter}</code>}
        </span>
        <span className="spacer" />
        <div className="segmented" role="group" aria-label={t("Nivel de detalle")}>
          <button
            className={level === "queryPlanner" ? "active" : ""}
            onClick={() => setLevel("queryPlanner")}
            title={t("Solo el plan elegido; el servidor no ejecuta la consulta.")}
          >
            {t("Plan")}
          </button>
          <button
            className={level === "executionStats" ? "active" : ""}
            onClick={() => setLevel("executionStats")}
            title={t("Ejecuta la consulta (sin devolver documentos) y mide cuánto examina.")}
          >
            {t("Con medición")}
          </button>
        </div>
        <button onClick={() => setReload((r) => r + 1)} disabled={loading}>
          <Icon name="refresh" size={13} /> {t("Refrescar")}
        </button>
      </div>
      {error && (
        <div className="alert alert-error">
          <Icon name="alert" size={15} />
          <span>{error}</span>
        </div>
      )}
      {loading && !doc && <div className="loading">{t("Cargando…")}</div>}
      {doc !== null && !error && (
        <div className="section-scroll">
          {!plan.root && <div className="muted section-note">{t("El servidor no devolvió un plan que se pueda mostrar.")}</div>}
          {plan.collectionScan && (
            <div className="alert alert-warn">
              <Icon name="alert" size={15} />
              <span>{t("Recorre toda la colección (COLLSCAN): ningún índice sirve para este filtro.")}</span>
            </div>
          )}
          {plan.inMemorySort && (
            <div className="alert alert-warn">
              <Icon name="alert" size={15} />
              <span>{t("Ordena en memoria (SORT): un índice con ese orden evitaría ordenar.")}</span>
            </div>
          )}
          {ratio !== null && ratio > 10 && (
            <div className="alert alert-warn">
              <Icon name="alert" size={15} />
              <span>{t("Examina {n} documentos por cada uno que devuelve: el filtro es poco selectivo para sus índices.", { n: Math.round(ratio).toLocaleString() })}</span>
            </div>
          )}
          {plan.root && (
            <div className="stat-cards">
              <div className="stat-card">
                <span className="muted">{t("Etapa raíz")}</span>
                <strong>{plan.rootStage}</strong>
              </div>
              <div className="stat-card">
                <span className="muted">{t("Índices usados")}</span>
                <strong>{plan.indexes.length ? plan.indexes.join(", ") : t("ninguno")}</strong>
              </div>
              {plan.returned !== null && (
                <>
                  <div className="stat-card">
                    <span className="muted">{t("Devueltos")}</span>
                    <strong>{count(plan.returned)}</strong>
                  </div>
                  <div className="stat-card">
                    <span className="muted">{t("Claves examinadas")}</span>
                    <strong>{count(plan.keysExamined)}</strong>
                  </div>
                  <div className="stat-card">
                    <span className="muted">{t("Documentos examinados")}</span>
                    <strong>{count(plan.docsExamined)}</strong>
                  </div>
                  <div className="stat-card">
                    <span className="muted">{t("Tiempo")}</span>
                    <strong>{plan.millis ?? "—"} ms</strong>
                  </div>
                </>
              )}
              {plan.rejectedPlans > 0 && (
                <div className="stat-card">
                  <span className="muted">{t("Planes descartados")}</span>
                  <strong>{plan.rejectedPlans}</strong>
                </div>
              )}
            </div>
          )}
          {plan.root && (
            <div className="plan-tree">
              <Node node={plan.root} depth={0} />
            </div>
          )}
          <div className="plan-raw">
            <button className="ghost small" onClick={() => setRaw((r) => !r)} aria-expanded={raw}>
              {raw ? t("Ocultar respuesta completa") : t("Ver respuesta completa")}
            </button>
            {raw && <JsonTree value={doc} openDepth={2} />}
          </div>
        </div>
      )}
    </div>
  );
}

import { useEffect, useMemo, useRef, useState } from "react";
import { api, errorText, type SchemaChange, type SchemaComparison } from "../api";
import { copyText } from "../clipboard";
import { buildScript, defaultSelection, describeChange, groupChanges, warningText } from "../schemaScript";
import SqlEditor, { type SqlEditorHandle } from "./SqlEditor";
import Icon from "./Icon";
import { t } from "../i18n";

interface Props {
  sourceId: string;
  sourceSchema: string;
  targetId: string;
  targetSchema: string;
  sourceLabel: string;
  targetLabel: string;
  targetProduction: boolean;
  onOpenSql: (connId: string, sql: string) => void;
}

const ACTION_MARK: Record<string, string> = { create: "+", drop: "−", alter: "~", manual: "!" };

/** Resultado de comparar dos esquemas: cambios marcables y el script que los aplica al destino. */
export default function SchemaCompareTab(props: Props) {
  const { sourceId, sourceSchema, targetId, targetSchema, sourceLabel, targetLabel, targetProduction, onOpenSql } = props;
  const [result, setResult] = useState<SchemaComparison | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [reload, setReload] = useState(0);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [filter, setFilter] = useState("");
  const [copied, setCopied] = useState(false);
  const editor = useRef<SqlEditorHandle>(null);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError(null);
    api
      .schemaCompare(sourceId, sourceSchema, targetId, targetSchema)
      .then((r) => {
        if (cancelled) return;
        setResult(r);
        setSelected(defaultSelection(r.changes));
      })
      .catch((e) => !cancelled && setError(errorText(e)))
      .finally(() => !cancelled && setLoading(false));
    return () => {
      cancelled = true;
    };
  }, [sourceId, sourceSchema, targetId, targetSchema, reload]);

  const changes = result?.changes ?? [];
  const script = useMemo(
    () => buildScript(changes, selected, { targetSchema, sourceLabel, targetLabel }),
    [changes, selected, targetSchema, sourceLabel, targetLabel],
  );
  useEffect(() => {
    editor.current?.setText(script);
  }, [script]);

  const visible = useMemo(() => {
    const needle = filter.trim().toLowerCase();
    return needle ? changes.filter((c) => `${c.table ?? ""} ${c.object} ${c.kind} ${c.action}`.toLowerCase().includes(needle)) : changes;
  }, [changes, filter]);
  const groups = useMemo(() => groupChanges(visible), [visible]);

  const toggle = (ids: string[], on: boolean) =>
    setSelected((prev) => {
      const next = new Set(prev);
      for (const id of ids) {
        if (on) next.add(id);
        else next.delete(id);
      }
      return next;
    });

  const destructiveSelected = changes.filter((c) => c.destructive && selected.has(c.id)).length;
  const copy = async () => {
    setCopied(await copyText(script));
    setTimeout(() => setCopied(false), 1500);
  };

  const row = (c: SchemaChange) => {
    const warning = warningText(c.warning);
    return (
      <label key={c.id} className={"cmp-item " + c.action}>
        <input type="checkbox" checked={selected.has(c.id)} onChange={(e) => toggle([c.id], e.target.checked)} />
        <span className={"cmp-mark " + c.action} aria-hidden>
          {ACTION_MARK[c.action] ?? "?"}
        </span>
        <span className="cmp-text">
          {describeChange(c)}
          {c.detail && c.detail !== "replace" && <span className="muted"> · {c.detail}</span>}
          {c.detail === "replace" && <span className="muted"> · {t("cambia su definición")}</span>}
        </span>
        {c.destructive && <span className="chip chip-warn">{t("destructivo")}</span>}
        {warning && (
          <span title={warning} className="cmp-warn">
            <Icon name="alert" size={13} />
          </span>
        )}
      </label>
    );
  };

  return (
    <div className={"tab-body" + (targetProduction ? " is-prod" : "")}>
      <div className="toolbar wrap">
        <span className="chip chip-plain" title={t("Origen")}>
          {sourceLabel}
        </span>
        <span aria-hidden>→</span>
        <span className="chip chip-plain" title={t("Destino")}>
          {targetLabel}
        </span>
        {result && (
          <span className="muted">
            {t("{n} cambios · {same} objetos iguales", { n: changes.length, same: result.identical })}
          </span>
        )}
        <span className="spacer" />
        <button onClick={() => setReload((r) => r + 1)} disabled={loading}>
          <Icon name="refresh" size={13} /> {t("Comparar de nuevo")}
        </button>
      </div>

      {targetProduction && (
        <div className="alert alert-warn">
          <Icon name="alert" size={15} />
          <span>{t("El destino es una conexión de producción. Revisa el script con cuidado antes de ejecutarlo.")}</span>
        </div>
      )}
      {error && (
        <div className="alert alert-error">
          <Icon name="alert" size={15} />
          <span>{error}</span>
        </div>
      )}
      {loading && !result && <div className="loading">{t("Comparando…")}</div>}
      {result && changes.length === 0 && (
        <div className="empty-hint">
          <p>{t("Los dos esquemas son iguales en lo que se compara.")}</p>
          <p className="muted">{t("Se comparan tablas, columnas, restricciones, índices, triggers, vistas, funciones, tipos y secuencias. No se comparan permisos, particiones ni el orden de las columnas.")}</p>
        </div>
      )}

      {result && changes.length > 0 && (
        <div className="cmp-body">
          <div className="cmp-list">
            <div className="cmp-tools">
              <input aria-label={t("Filtrar cambios")} placeholder={t("Filtrar cambios…")} value={filter} onChange={(e) => setFilter(e.target.value)} />
              <button className="small" onClick={() => setSelected(new Set(changes.map((c) => c.id)))}>
                {t("Todo")}
              </button>
              <button className="small" onClick={() => setSelected(defaultSelection(changes))} title={t("Todo menos lo destructivo")}>
                {t("Seguro")}
              </button>
              <button className="small" onClick={() => setSelected(new Set())}>
                {t("Nada")}
              </button>
            </div>
            <div className="cmp-groups">
              {groups.map((g) => {
                const ids = g.changes.map((c) => c.id);
                const all = ids.every((id) => selected.has(id));
                return (
                  <section key={g.key} className="cmp-group">
                    <header>
                      <input type="checkbox" checked={all} onChange={(e) => toggle(ids, e.target.checked)} aria-label={t("Marcar el grupo")} />
                      <strong>{g.title}</strong>
                      <span className="chip chip-plain">{g.changes.length}</span>
                    </header>
                    {g.changes.map(row)}
                  </section>
                );
              })}
            </div>
          </div>

          <div className="cmp-script">
            <div className="toolbar wrap">
              <span className="muted">
                {t("{n} cambios en el script", { n: selected.size })}
                {destructiveSelected > 0 && " · " + t("{n} destructivos", { n: destructiveSelected })}
              </span>
              <span className="spacer" />
              <button onClick={() => void copy()} disabled={!script}>
                <Icon name="copy" size={12} /> {copied ? t("Copiado") : t("Copiar")}
              </button>
              <button onClick={() => onOpenSql(targetId, script)} disabled={!script} title={t("Abre el script en un editor SQL de la conexión destino, sin ejecutarlo")}>
                <Icon name="terminal" size={12} /> {t("Abrir en editor SQL")}
              </button>
            </div>
            <div className="ddl-editor">
              <SqlEditor ref={editor} initialValue={script} readOnly fill onRun={() => undefined} onFormat={() => undefined} />
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

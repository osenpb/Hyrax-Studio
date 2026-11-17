import { useEffect, useMemo, useState } from "react";
import { api, errorText, type ReviewFinding } from "../api";
import { copyText } from "../clipboard";
import { fixScript, message, RULES } from "../reviewMessages";
import Icon from "./Icon";
import { t } from "../i18n";

interface Props {
  connId: string;
  /** Un esquema, o `null` para todos los de usuario de la base. */
  schema: string | null;
  production: boolean;
  onOpenTable: (schema: string, table: string) => void;
  onOpenSql: (sql: string) => void;
}

const PAGE = 100;

/** Revisión de diseño: malas prácticas del catálogo con su explicación y, cuando hay, la corrección en SQL. */
export default function ReviewTab({ connId, schema, production, onOpenTable, onOpenSql }: Props) {
  const [findings, setFindings] = useState<ReviewFinding[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [reload, setReload] = useState(0);
  const [onlyWarnings, setOnlyWarnings] = useState(false);
  const [rule, setRule] = useState<string | null>(null);
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  const [copied, setCopied] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError(null);
    api
      .designReview(connId, schema)
      .then((list) => !cancelled && setFindings(list))
      .catch((e) => !cancelled && setError(errorText(e)))
      .finally(() => !cancelled && setLoading(false));
    return () => {
      cancelled = true;
    };
  }, [connId, schema, reload]);

  const visible = useMemo(
    () => (findings ?? []).filter((f) => (!onlyWarnings || f.severity === "warning") && (!rule || f.rule === rule)),
    [findings, onlyWarnings, rule],
  );
  const counts = useMemo(() => {
    const map = new Map<string, number>();
    for (const f of findings ?? []) map.set(f.rule, (map.get(f.rule) ?? 0) + 1);
    return map;
  }, [findings]);
  const warnings = (findings ?? []).filter((f) => f.severity === "warning").length;
  const infos = (findings ?? []).length - warnings;

  const copy = async (key: string, text: string) => {
    await copyText(text);
    setCopied(key);
    setTimeout(() => setCopied((c) => (c === key ? null : c)), 1500);
  };

  const groups = RULES.map((r) => ({ meta: r, items: visible.filter((f) => f.rule === r.rule) })).filter((g) => g.items.length > 0);
  const allFixes = fixScript(visible);

  return (
    <div className={"tab-body" + (production ? " is-prod" : "")}>
      <div className="toolbar wrap">
        <span className="chip chip-plain">
          <Icon name="search" size={13} /> {schema ?? t("Todos los schemas")}
        </span>
        {findings && (
          <span className="muted">
            {t("{w} avisos · {i} a tener en cuenta", { w: warnings, i: infos })}
          </span>
        )}
        <span className="spacer" />
        <label className="ops-auto">
          <input type="checkbox" checked={onlyWarnings} onChange={(e) => setOnlyWarnings(e.target.checked)} /> {t("Solo avisos")}
        </label>
        <select aria-label={t("Regla")} value={rule ?? ""} onChange={(e) => setRule(e.target.value || null)}>
          <option value="">{t("Todas las reglas")}</option>
          {RULES.filter((r) => counts.has(r.rule)).map((r) => (
            <option key={r.rule} value={r.rule}>
              {t(r.title)} ({counts.get(r.rule)})
            </option>
          ))}
        </select>
        <button onClick={() => onOpenSql(allFixes)} disabled={!allFixes} title={t("Abre las correcciones visibles como un script, sin ejecutarlas")}>
          <Icon name="terminal" size={13} /> {t("Correcciones en el editor SQL")}
        </button>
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
      {loading && !findings && <div className="loading">{t("Revisando…")}</div>}
      {findings && findings.length === 0 && (
        <div className="empty-hint">
          <p>{t("No se encontró ninguna de las malas prácticas que se revisan.")}</p>
          <p className="muted">{RULES.map((r) => t(r.title)).join(" · ")}</p>
        </div>
      )}

      <div className="review-list">
        {groups.map(({ meta, items }) => {
          const open = expanded.has(meta.rule);
          const shown = open ? items : items.slice(0, PAGE);
          return (
            <section key={meta.rule} className="review-group">
              <header>
                <strong>{t(meta.title)}</strong>
                <span className="chip chip-plain">{items.length}</span>
                <span className="spacer" />
                {items.some((i) => i.fix) && (
                  <button className="small" onClick={() => onOpenSql(fixScript(items))}>
                    <Icon name="terminal" size={12} /> {t("Corregir en el editor SQL")}
                  </button>
                )}
              </header>
              <p className="muted review-why">{t(meta.why)}</p>
              {shown.map((f, i) => {
                const key = `${f.rule}:${f.schema}.${f.table}:${f.objects.join(",")}:${i}`;
                return (
                  <div key={key} className={"review-item " + f.severity}>
                    <Icon name="alert" size={13} className={f.severity === "warning" ? "review-warn" : "review-info"} />
                    <span className="review-text">{message(f)}</span>
                    <button className="ghost small" onClick={() => onOpenTable(f.schema, f.table)} title={t("Abrir los datos de la tabla")}>
                      <Icon name="open" size={12} />
                    </button>
                    {f.fix && (
                      <>
                        <button className="ghost small" onClick={() => void copy(key, f.fix!)} title={f.fix}>
                          <Icon name="copy" size={12} /> {copied === key ? t("Copiado") : t("Copiar corrección")}
                        </button>
                        <button className="ghost small" onClick={() => onOpenSql(fixScript([f]))} title={t("Abrir la corrección en el editor SQL")}>
                          <Icon name="terminal" size={12} />
                        </button>
                      </>
                    )}
                  </div>
                );
              })}
              {items.length > PAGE && !open && (
                <button className="ghost small" onClick={() => setExpanded((s) => new Set(s).add(meta.rule))}>
                  {t("Mostrar los {n} hallazgos", { n: items.length })}
                </button>
              )}
            </section>
          );
        })}
      </div>
    </div>
  );
}

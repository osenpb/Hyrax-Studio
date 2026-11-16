import { useEffect, useMemo, useState } from "react";
import { api, errorText } from "../api";
import { inferSchema } from "../mongoSchema";
import Icon from "./Icon";
import { t } from "../i18n";

interface Props {
  profileId: string;
  database: string;
  collection: string;
}

const SAMPLE_SIZES = [50, 100, 200];

/** Esquema inferido de una muestra aleatoria: campos, tipos y en cuántos documentos aparece cada uno. */
export default function MongoSchemaView({ profileId, database, collection }: Props) {
  const [size, setSize] = useState(100);
  const [docs, setDocs] = useState<Record<string, unknown>[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [reload, setReload] = useState(0);
  const [filter, setFilter] = useState("");

  useEffect(() => {
    let cancelled = false;
    setError(null);
    setDocs(null);
    api
      .mongoAggregate(profileId, database, collection, JSON.stringify([{ $sample: { size } }]), size)
      .then((page) => !cancelled && setDocs(page.documents.map((d) => JSON.parse(d) as Record<string, unknown>)))
      .catch((e) => !cancelled && setError(errorText(e)));
    return () => {
      cancelled = true;
    };
  }, [profileId, database, collection, size, reload]);

  const schema = useMemo(() => (docs ? inferSchema(docs) : null), [docs]);
  const shown = useMemo(() => {
    if (!schema) return [];
    const needle = filter.trim().toLowerCase();
    return needle ? schema.fields.filter((f) => f.path.toLowerCase().includes(needle)) : schema.fields;
  }, [schema, filter]);

  return (
    <div className="mongo-section">
      <div className="toolbar wrap">
        <span className="muted">
          {docs
            ? t("Esquema inferido de {n} documentos al azar de {name}", { n: docs.length, name: `${database}.${collection}` })
            : t("Tomando una muestra…")}
        </span>
        <span className="spacer" />
        <select aria-label={t("Tamaño de la muestra")} value={size} onChange={(e) => setSize(Number(e.target.value))}>
          {SAMPLE_SIZES.map((s) => (
            <option key={s} value={s}>
              {t("Muestra de {n}", { n: s })}
            </option>
          ))}
        </select>
        <button onClick={() => setReload((r) => r + 1)}>
          <Icon name="refresh" size={13} /> {t("Nueva muestra")}
        </button>
      </div>
      <div className="ops-bar">
        <input
          className="ops-filter"
          aria-label={t("Filtrar campos")}
          placeholder={t("Filtrar campos…")}
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
        />
        <span className="muted">{t("MongoDB no tiene esquema fijo: esto describe lo que hay en la muestra, no lo que se garantiza.")}</span>
      </div>
      {error && (
        <div className="alert alert-error">
          <Icon name="alert" size={15} />
          <span>{error}</span>
        </div>
      )}
      {schema?.truncated && (
        <div className="alert alert-warn">
          <Icon name="alert" size={15} />
          <span>{t("Hay más de 500 campos distintos: se muestran los primeros.")}</span>
        </div>
      )}
      {!docs && !error && <div className="loading">{t("Cargando…")}</div>}
      {docs && docs.length === 0 && (
        <div className="empty-hint">
          <p>{t("La colección está vacía.")}</p>
        </div>
      )}
      {docs && docs.length > 0 && (
        <div className="section-scroll">
          <table className="data-table">
            <thead>
              <tr>
                <th>{t("Campo")}</th>
                <th>{t("Tipos")}</th>
                <th className="num">{t("En documentos")}</th>
              </tr>
            </thead>
            <tbody>
              {shown.map((f) => (
                <tr key={f.path}>
                  <td style={{ paddingLeft: 10 + f.depth * 16 }}>
                    <code>{f.path.split(".").pop()}</code>
                    {f.depth > 0 && <span className="muted schema-path"> {f.path}</span>}
                  </td>
                  <td>
                    {f.types.map((ty) => (
                      <span key={ty.kind} className="chip chip-plain" title={`${ty.count} (${ty.percent.toFixed(0)}%)`}>
                        {ty.kind}
                        {f.types.length > 1 && ` ${ty.percent.toFixed(0)}%`}
                      </span>
                    ))}
                  </td>
                  <td className="num">
                    <span className="presence-bar" aria-hidden>
                      <span style={{ width: `${f.presence}%` }} />
                    </span>
                    {f.presence.toFixed(f.presence === 100 ? 0 : 1)}%
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}

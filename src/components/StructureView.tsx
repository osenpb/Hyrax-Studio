import type { ReactNode } from "react";
import type { ForeignKey, TableStructure } from "../api";
import { bytes, count } from "../format";
import Icon from "./Icon";
import { t } from "../i18n";

interface Props {
  structure: TableStructure | null;
  error: string | null;
  onOpenTable: (schema: string, table: string) => void;
}

const cols = (names: string[]) => names.join(", ");

/** Familia de un tipo, para darle color: se reconoce por el nombre, también en arreglos y con longitud. */
export function typeFamily(dataType: string): "number" | "text" | "time" | "bool" | "json" | "id" | "other" {
  const type = dataType.toLowerCase();
  if (type.endsWith("[]") || /^(json|jsonb|xml)\b/.test(type)) return "json";
  if (/^(timestamp|date|time|interval|datetime)/.test(type)) return "time";
  if (/^(bool)/.test(type)) return "bool";
  if (/^(uuid|oid)\b/.test(type)) return "id";
  if (/^(small|big|tiny|medium)?(int|serial)|^(integer|numeric|decimal|real|double|float|money)/.test(type)) return "number";
  if (/(char|text|clob|name$)/.test(type)) return "text";
  return "other";
}

function Section({ id, icon, title, count, children }: { id: string; icon: string; title: string; count?: number; children: ReactNode }) {
  return (
    <section className={"struct-section struct-" + id}>
      <h3>
        <Icon name={icon} size={13} />
        <span>{count === undefined ? title : `${title} (${count})`}</span>
      </h3>
      {children}
    </section>
  );
}

const Chip = ({ tone, children }: { tone: string; children: ReactNode }) => <span className={"struct-chip chip-" + tone}>{children}</span>;

function FkTable({
  fks,
  incoming,
  onOpenTable,
}: {
  fks: ForeignKey[];
  incoming: boolean;
  onOpenTable: (schema: string, table: string) => void;
}) {
  return (
    <table className="grid struct-table">
      <thead>
        <tr>
          <th>{t("Nombre")}</th>
          <th>{incoming ? t("Tabla que referencia") : t("Columnas")}</th>
          <th>{incoming ? t("Columnas referenciadas aquí") : t("Referencia a")}</th>
          <th>{t("Al actualizar")}</th>
          <th>{t("Al eliminar")}</th>
          <th />
        </tr>
      </thead>
      <tbody>
        {fks.map((fk) => {
          const target = incoming
            ? { schema: fk.schema, table: fk.table }
            : { schema: fk.refSchema, table: fk.refTable };
          return (
            <tr key={`${fk.schema}.${fk.table}.${fk.name}`}>
              <td className="struct-name">{fk.name}</td>
              <td className={incoming ? "struct-ref" : ""}>{incoming ? `${fk.schema}.${fk.table} (${cols(fk.columns)})` : cols(fk.columns)}</td>
              <td className={incoming ? "" : "struct-ref"}>
                {incoming
                  ? cols(fk.refColumns)
                  : `${fk.refSchema}.${fk.refTable} (${cols(fk.refColumns)})`}
              </td>
              <td>
                <Chip tone={fk.onUpdate === "NO ACTION" ? "quiet" : "warn"}>{fk.onUpdate}</Chip>
              </td>
              <td>
                <Chip tone={fk.onDelete === "CASCADE" ? "danger" : fk.onDelete === "NO ACTION" ? "quiet" : "warn"}>{fk.onDelete}</Chip>
              </td>
              <td>
                <button
                  className="small"
                  title={t("Abrir {name}", { name: `${target.schema}.${target.table}` })}
                  onClick={() => onOpenTable(target.schema, target.table)}
                >
                  <Icon name="open" size={11} /> {t("Abrir")}
                </button>
              </td>
            </tr>
          );
        })}
      </tbody>
    </table>
  );
}

export default function StructureView({ structure, error, onOpenTable }: Props) {
  if (error) {
    return (
      <div className="alert alert-error">
        <Icon name="alert" size={15} />
        <span>{error}</span>
      </div>
    );
  }
  if (!structure) return <div className="grid-empty">{t("Cargando estructura…")}</div>;
  const fkColumns = new Set(structure.foreignKeys.flatMap((fk) => fk.columns));
  const plainConstraints = structure.constraints.filter((c) => c.kind !== "foreign");
  const s = structure.stats;

  return (
    <div className="structure">
      {structure.comment && <p className="struct-comment">{structure.comment}</p>}

      <Section id="columns" icon="table" title={t("Columnas")} count={structure.columns.length}>
        <table className="grid struct-table">
          <thead>
            <tr>
              <th className="rownum">#</th>
              <th>{t("Columna")}</th>
              <th>{t("Tipo")}</th>
              <th>{t("Nulo")}</th>
              <th>{t("Por defecto")}</th>
              <th>PK</th>
              <th>FK</th>
              <th>{t("Comentario")}</th>
            </tr>
          </thead>
          <tbody>
            {structure.columns.map((c, i) => (
              <tr key={c.name} className={c.isPrimaryKey ? "struct-pk" : undefined}>
                <td className="rownum">{i + 1}</td>
                <td className="struct-name">{c.name}</td>
                <td>
                  <span className={"struct-type type-" + typeFamily(c.dataType)}>{c.dataType}</span>
                  {c.identity && <span className="tag tag-ok">identity {c.identity.toLowerCase()}</span>}
                  {c.generated && <span className="tag tag-ok">{t("generada")}</span>}
                </td>
                <td>
                  <Chip tone={c.nullable ? "quiet" : "accent"}>{c.nullable ? t("sí") : t("no")}</Chip>
                </td>
                <td className={c.default === null ? "null" : ""}>{c.default ?? "—"}</td>
                <td>
                  {c.isPrimaryKey && (
                    <Chip tone="warn">
                      <Icon name="key" size={11} /> PK
                    </Chip>
                  )}
                </td>
                <td>
                  {fkColumns.has(c.name) && (
                    <Chip tone="fk">
                      <Icon name="foreign" size={11} /> FK
                    </Chip>
                  )}
                </td>
                <td className={c.comment ? "" : "null"}>{c.comment ?? "—"}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </Section>

      <Section id="fks" icon="foreign" title={t("Claves foráneas")} count={structure.foreignKeys.length}>
        {structure.foreignKeys.length === 0 ? (
          <p className="muted struct-none">{t("Esta tabla no referencia a otras.")}</p>
        ) : (
          <FkTable fks={structure.foreignKeys} incoming={false} onOpenTable={onOpenTable} />
        )}
      </Section>

      <Section id="refs" icon="goto" title={t("Referenciada por")} count={structure.referencedBy.length}>
        {structure.referencedBy.length === 0 ? (
          <p className="muted struct-none">{t("Ninguna otra tabla la referencia.")}</p>
        ) : (
          <FkTable fks={structure.referencedBy} incoming onOpenTable={onOpenTable} />
        )}
      </Section>

      <Section id="indexes" icon="search" title={t("Índices")} count={structure.indexes.length}>
        {structure.indexes.length === 0 ? (
          <p className="muted struct-none">{t("Sin índices.")}</p>
        ) : (
          <table className="grid struct-table">
            <thead>
              <tr>
                <th>{t("Nombre")}</th>
                <th>{t("Definición")}</th>
                <th>{t("Tipo")}</th>
                <th>{t("Tamaño")}</th>
              </tr>
            </thead>
            <tbody>
              {structure.indexes.map((i) => (
                <tr key={i.name}>
                  <td className="struct-name">{i.name}</td>
                  <td className="wrap-cell">{i.definition}</td>
                  <td>
                    <Chip tone={i.primary ? "warn" : i.unique ? "ok" : "quiet"}>{i.primary ? t("primaria") : i.unique ? t("única") : t("normal")}</Chip>
                    {!i.valid && <span className="tag tag-danger">{t("inválido")}</span>}
                  </td>
                  <td>{bytes(i.sizeBytes)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </Section>

      <Section id="constraints" icon="lock" title={t("Restricciones")} count={plainConstraints.length}>
        {plainConstraints.length === 0 ? (
          <p className="muted struct-none">{t("Sin restricciones de clave, unicidad ni CHECK.")}</p>
        ) : (
          <table className="grid struct-table">
            <thead>
              <tr>
                <th>{t("Nombre")}</th>
                <th>{t("Tipo")}</th>
                <th>{t("Definición")}</th>
              </tr>
            </thead>
            <tbody>
              {plainConstraints.map((c) => (
                <tr key={c.name}>
                  <td className="struct-name">{c.name}</td>
                  <td>
                    <Chip tone={c.kind === "primary" ? "warn" : c.kind === "unique" ? "ok" : "accent"}>{c.kind}</Chip>
                    {!c.validated && <span className="tag tag-warn">{t("sin validar")}</span>}
                  </td>
                  <td className="wrap-cell">{c.definition}</td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </Section>

      <Section id="triggers" icon="func" title={t("Triggers")} count={structure.triggers.length}>
        {structure.triggers.length === 0 ? (
          <p className="muted struct-none">{t("Sin triggers.")}</p>
        ) : (
          <table className="grid struct-table">
            <thead>
              <tr>
                <th>{t("Nombre")}</th>
                <th>{t("Definición")}</th>
                <th>{t("Estado")}</th>
              </tr>
            </thead>
            <tbody>
              {structure.triggers.map((t) => (
                <tr key={t.name}>
                  <td className="struct-name">{t.name}</td>
                  <td className="wrap-cell">{t.definition}</td>
                  <td>
                    <Chip tone={t.enabled ? "ok" : "danger"}>{t.enabled ? "activo" : "desactivado"}</Chip>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </Section>

      <Section id="stats" icon="chart" title={t("Estadísticas")}>
        <dl className="stats">
          <div>
            <dt>{t("Filas (estimado)")}</dt>
            <dd>{count(s.estimatedRows)}</dd>
          </div>
          <div>
            <dt>{t("Tamaño total")}</dt>
            <dd>{bytes(s.totalBytes)}</dd>
          </div>
          <div>
            <dt>{t("Datos / índices")}</dt>
            <dd>{bytes(s.tableBytes)} / {bytes(s.indexBytes)}</dd>
          </div>
          <div>
            <dt>{t("Filas muertas")}</dt>
            <dd>{count(s.deadTuples)}</dd>
          </div>
          <div>
            <dt>{t("Último vacuum")}</dt>
            <dd>{s.lastVacuum ?? "nunca"}</dd>
          </div>
          <div>
            <dt>{t("Último analyze")}</dt>
            <dd>{s.lastAnalyze ?? "nunca"}</dd>
          </div>
          <div>
            <dt>{t("Lecturas secuenciales / por índice")}</dt>
            <dd>{count(s.seqScans)} / {count(s.idxScans)}</dd>
          </div>
        </dl>
      </Section>
    </div>
  );
}

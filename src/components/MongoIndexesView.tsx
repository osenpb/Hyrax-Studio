import { useEffect, useState } from "react";
import { api, errorText, type MongoCollectionStats, type MongoIndex } from "../api";
import { bytes, count } from "../format";
import Icon from "./Icon";
import { IndexDialog } from "./MongoWriteDialogs";
import { t } from "../i18n";

interface Props {
  profileId: string;
  database: string;
  collection: string;
  production?: boolean;
  readOnly?: boolean;
}

function keyText(index: MongoIndex): string {
  return index.keys
    .map((k) => (k.direction === "1" ? `${k.field} ↑` : k.direction === "-1" ? `${k.field} ↓` : `${k.field} (${k.direction})`))
    .join(", ");
}

function properties(index: MongoIndex): string[] {
  const list: string[] = [];
  if (index.unique) list.push(t("único"));
  if (index.sparse) list.push(t("sparse"));
  if (index.ttlSeconds !== null) list.push(t("TTL {n} s", { n: index.ttlSeconds.toLocaleString() }));
  if (index.partialFilter) list.push(t("parcial"));
  return list;
}

/** Índices de una colección con su tamaño y uso, y las estadísticas de almacenamiento. */
export default function MongoIndexesView({ profileId, database, collection, production = false, readOnly = true }: Props) {
  const [creating, setCreating] = useState(false);
  const [dropping, setDropping] = useState<string | null>(null);
  const [typed, setTyped] = useState("");
  const [notice, setNotice] = useState<string | null>(null);
  const [indexes, setIndexes] = useState<MongoIndex[] | null>(null);
  const [stats, setStats] = useState<MongoCollectionStats | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [reload, setReload] = useState(0);

  useEffect(() => {
    let cancelled = false;
    setError(null);
    api
      .mongoIndexes(profileId, database, collection)
      .then((list) => !cancelled && setIndexes(list))
      .catch((e) => !cancelled && setError(errorText(e)));
    api
      .mongoCollectionStats(profileId, database, collection)
      .then((s) => !cancelled && setStats(s))
      .catch(() => !cancelled && setStats(null));
    return () => {
      cancelled = true;
    };
  }, [profileId, database, collection, reload]);

  const cards: [string, string][] = stats
    ? [
        [t("Documentos"), count(stats.documents)],
        [t("Tamaño de los datos"), bytes(stats.dataSize)],
        [t("Tamaño medio"), bytes(stats.avgDocumentSize)],
        [t("Almacenamiento"), bytes(stats.storageSize)],
        [t("Índices"), `${count(stats.indexCount)} · ${bytes(stats.totalIndexSize)}`],
      ]
    : [];

  return (
    <div className="mongo-section">
      <div className="toolbar wrap">
        <span className="muted">{t("Índices y estadísticas de {name}", { name: `${database}.${collection}` })}</span>
        <span className="spacer" />
        {!readOnly && (
          <button onClick={() => setCreating(true)} title={t("Crea un índice en esta colección")}>
            <Icon name="plus" size={13} /> {t("Crear índice…")}
          </button>
        )}
        <button onClick={() => setReload((r) => r + 1)}>
          <Icon name="refresh" size={13} /> {t("Refrescar")}
        </button>
      </div>
      {notice && <div className="alert alert-ok">{notice}</div>}
      {error && (
        <div className="alert alert-error">
          <Icon name="alert" size={15} />
          <span>{error}</span>
        </div>
      )}
      {cards.length > 0 && (
        <div className="stat-cards">
          {cards.map(([label, value]) => (
            <div key={label} className="stat-card">
              <span className="muted">{label}</span>
              <strong>{value}</strong>
              {label === t("Almacenamiento") && stats?.capped && <small>{t("colección limitada (capped)")}</small>}
            </div>
          ))}
        </div>
      )}
      {stats && stats.documents === null && (
        <div className="muted section-note">{t("Esta colección no tiene estadísticas de almacenamiento (es una vista o el servidor no las entrega).")}</div>
      )}
      {!indexes && !error && <div className="loading">{t("Cargando…")}</div>}
      {indexes && (
        <div className="section-scroll">
          <table className="data-table">
            <thead>
              <tr>
                <th>{t("Nombre")}</th>
                <th>{t("Campos")}</th>
                <th>{t("Propiedades")}</th>
                <th className="num">{t("Tamaño")}</th>
                <th className="num">{t("Usos")}</th>
                <th>{t("Desde")}</th>
                {!readOnly && <th />}
              </tr>
            </thead>
            <tbody>
              {indexes.map((i) => {
                const unused = i.accesses === 0 && i.name !== "_id_";
                return (
                  <tr key={i.name}>
                    <td>
                      <code>{i.name}</code>
                    </td>
                    <td>{keyText(i)}</td>
                    <td>
                      {properties(i).map((p) => (
                        <span key={p} className="chip chip-plain" title={p === t("parcial") ? i.partialFilter ?? undefined : undefined}>
                          {p}
                        </span>
                      ))}
                    </td>
                    <td className="num">{bytes(i.sizeBytes)}</td>
                    <td className="num">
                      {count(i.accesses)}
                      {unused && (
                        <span className="chip chip-warn" title={t("Nunca se ha usado desde que el servidor registra el uso. Un índice sin uso solo cuesta espacio y escrituras.")}>
                          {t("sin uso")}
                        </span>
                      )}
                    </td>
                    <td>{i.since ? new Date(i.since).toLocaleString() : "—"}</td>
                    {!readOnly && (
                      <td>
                        {i.name !== "_id_" &&
                          !production &&
                          (dropping === i.name ? (
                            <>
                              {production && (
                                <input
                                  className="port"
                                  aria-label={t("Nombre de la base para confirmar")}
                                  placeholder={database}
                                  value={typed}
                                  onChange={(e) => setTyped(e.target.value)}
                                />
                              )}
                              <button
                                className="small danger"
                                disabled={production && typed !== database}
                                onClick={() =>
                                  void api
                                    .mongoDropIndex(profileId, database, collection, i.name, production ? typed : "")
                                    .then((m) => {
                                      setNotice(m);
                                      setDropping(null);
                                      setTyped("");
                                      setReload((r) => r + 1);
                                    })
                                    .catch((e) => setError(errorText(e)))
                                }
                              >
                                {t("Eliminar")}
                              </button>
                              <button className="small" onClick={() => setDropping(null)}>
                                {t("Cancelar")}
                              </button>
                            </>
                          ) : (
                            <button className="ghost icon-btn" aria-label={t("Eliminar índice {name}", { name: i.name })} onClick={() => setDropping(i.name)}>
                              <Icon name="trash" size={12} />
                            </button>
                          ))}
                      </td>
                    )}
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
      {creating && (
        <IndexDialog
          target={{ profileId, database, collection, production }}
          onDone={(m) => {
            setCreating(false);
            setNotice(m);
            setReload((r) => r + 1);
          }}
          onClose={() => setCreating(false)}
        />
      )}
    </div>
  );
}

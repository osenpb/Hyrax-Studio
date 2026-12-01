import { useEffect, useState } from "react";
import { api, errorText, type KvBulkPreview, type KvKind } from "../api";
import Icon from "./Icon";
import ModeChip from "./ModeChip";
import { t } from "../i18n";

interface Props {
  profileId: string;
  db: number;
  /** Patrón `MATCH` de Redis (con los comodines ya escapados si viene de una carpeta). */
  pattern: string;
  kind: KvKind | null;
  production: boolean;
  /** `host:puerto`, lo que se escribe para habilitar la escritura en producción. */
  serverLabel: string;
  readOnly: boolean;
  onSetReadOnly: (readOnly: boolean, confirm?: string) => Promise<void>;
  onClose: () => void;
  onDeleted: (deleted: number) => void;
}

/** Vista previa y confirmación del borrado de todas las claves que coinciden con un patrón. */
export default function RedisBulkDeleteDialog(props: Props) {
  const { profileId, db, pattern, kind, production, readOnly } = props;
  const [preview, setPreview] = useState<KvBulkPreview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState(false);

  const load = async () => {
    setPreview(null);
    setError(null);
    try {
      setPreview(await api.kvBulkPreview(profileId, db, pattern, kind));
    } catch (e) {
      setError(errorText(e));
    }
  };
  useEffect(() => {
    void load();
    // Se mira una vez al abrir; «Volver a mirar» la repite.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const wanted = preview ? `${pattern.trim()} ${preview.count}` : "";
  const confirmed = !production || typed.trim() === wanted;
  const canDelete = !!preview && preview.count > 0 && !preview.capped && !readOnly && confirmed && !busy;

  const run = async () => {
    if (!preview || !canDelete) return;
    setBusy(true);
    setError(null);
    try {
      const done = await api.kvBulkDelete(profileId, db, pattern, kind, preview.count, production ? typed.trim() : undefined);
      props.onDeleted(done.deleted);
      props.onClose();
    } catch (e) {
      setError(errorText(e));
      setBusy(false);
    }
  };

  return (
    <div className="modal-backdrop" onMouseDown={props.onClose}>
      <div className="modal small" role="dialog" aria-label={t("Borrar claves por patrón")} onMouseDown={(e) => e.stopPropagation()}>
        <h2>{t("Borrar claves por patrón")}</h2>
        <p>
          {t("Base")} <strong>db{db}</strong> · {t("patrón")} <code>{pattern}</code>
          {kind && (
            <>
              {" "}
              · {t("tipo")} <code>{kind}</code>
            </>
          )}
        </p>
        <div className="toolbar">
          <ModeChip
            readOnly={readOnly}
            production={production}
            database={props.serverLabel}
            target="server"
            onSet={props.onSetReadOnly}
            onError={setError}
          />
        </div>
        {!preview && !error && <p className="muted">{t("Contando las claves que coinciden…")}</p>}
        {preview && (
          <>
            <p>
              {preview.capped
                ? t("Coinciden más de {n} claves.", { n: preview.max })
                : t("Coinciden {n} claves.", { n: preview.count })}
            </p>
            {preview.sample.length > 0 && (
              <ul className="kv-sample" aria-label={t("Muestra de las claves")}>
                {preview.sample.map((k) => (
                  <li key={k}>
                    <code>{k}</code>
                  </li>
                ))}
                {preview.count > preview.sample.length && <li className="muted">…</li>}
              </ul>
            )}
            {preview.capped && (
              <div className="alert alert-error">
                <Icon name="alert" size={15} />
                <span>{t("Son demasiadas: se borran como mucho {n} por confirmación. Afina el patrón.", { n: preview.max })}</span>
              </div>
            )}
            {preview.count === 0 && <p className="muted">{t("No hay claves que borrar.")}</p>}
            {readOnly && preview.count > 0 && !preview.capped && (
              <p className="muted">{t("Habilita la escritura para borrar.")}</p>
            )}
            {production && preview.count > 0 && !preview.capped && (
              <label>
                <span>
                  {t("Producción: escribe")} <strong>{wanted}</strong> {t("para confirmar")}
                </span>
                <input aria-label={t("Confirmación del borrado")} value={typed} onChange={(e) => setTyped(e.target.value)} spellCheck={false} />
              </label>
            )}
          </>
        )}
        {error && (
          <div className="alert alert-error">
            <Icon name="alert" size={15} />
            <span>{error}</span>
          </div>
        )}
        <div className="modal-actions">
          <button onClick={() => void load()} disabled={busy}>
            {t("Volver a mirar")}
          </button>
          <span className="spacer" />
          <button onClick={props.onClose}>{t("Cancelar")}</button>
          <button className="danger" disabled={!canDelete} onClick={() => void run()}>
            {preview && preview.count > 0 && !preview.capped ? t("Borrar {n} claves", { n: preview.count }) : t("Borrar")}
          </button>
        </div>
      </div>
    </div>
  );
}

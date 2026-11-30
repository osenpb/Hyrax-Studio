import { useState } from "react";
import { api, errorText, type ConnectionProfile, type ImportPreview } from "../api";
import { engineSpec } from "../engines";
import { t } from "../i18n";
import Icon from "./Icon";

interface Props {
  preview: ImportPreview;
  onDone: (imported: number) => void;
  onClose: () => void;
}

/** Los avisos del backend son códigos; aquí se vuelven texto. */
function noteText(code: string): string {
  switch (code) {
    case "no_user":
      return t("Falta el usuario: el programa de origen lo guarda cifrado. Complétalo al editar la conexión.");
    case "ssl_prefer":
      return t("TLS «prefer» importado como «cifrar»: si el servidor no admite TLS, la conexión fallará.");
    case "ssh_agent":
      return t("Usaba ssh-agent en el programa de origen, que Hyrax todavía no admite: el túnel pide clave o contraseña.");
    case "ssh_no_user":
      return t("Falta el usuario del túnel SSH.");
    default:
      return code;
  }
}

const sourceLabel = (source: string) => (source === "dbeaver" ? "DBeaver" : "pgAdmin");

/**
 * Vista previa de las conexiones leídas de DBeaver o pgAdmin. No se importan contraseñas (ni las lee
 * el backend): cada conexión se completa después con su contraseña. Todo entra en solo lectura.
 */
export default function ImportConnectionsDialog({ preview, onDone, onClose }: Props) {
  const [chosen, setChosen] = useState<boolean[]>(() => preview.candidates.map((c) => !c.duplicate));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const count = chosen.filter(Boolean).length;

  const run = async () => {
    setBusy(true);
    setError(null);
    const remaining = [...chosen];
    let saved = 0;
    try {
      for (const [i, c] of preview.candidates.entries()) {
        if (!remaining[i]) continue;
        const profile: ConnectionProfile = { ...c.profile, id: crypto.randomUUID() };
        await api.saveProfile(profile);
        remaining[i] = false;
        saved++;
      }
      onDone(saved);
    } catch (e) {
      // Lo ya guardado se desmarca para no duplicarlo al reintentar.
      setChosen(remaining);
      setError(errorText(e));
      setBusy(false);
    }
  };

  return (
    <div className="modal-backdrop" onMouseDown={onClose}>
      <div
        className="modal import-connections"
        role="dialog"
        aria-label={t("Importar conexiones")}
        onMouseDown={(e) => e.stopPropagation()}
      >
        <h2>{t("Importar conexiones de {source}", { source: sourceLabel(preview.source) })}</h2>
        <p className="muted">
          <Icon name="lock" size={12} />{" "}
          {t("Las contraseñas no se importan ni se leen. Las conexiones entran en solo lectura y sin marca de producción, salvo las que ya eran de producción.")}
        </p>
        {preview.candidates.length === 0 ? (
          <div className="alert">{t("No hay conexiones de PostgreSQL ni de MongoDB en el archivo.")}</div>
        ) : (
          <ul className="import-list">
            {preview.candidates.map((c, i) => (
              <li key={i}>
                <label className="check">
                  <input
                    type="checkbox"
                    checked={chosen[i]}
                    onChange={(e) => setChosen(chosen.map((v, j) => (j === i ? e.target.checked : v)))}
                  />
                  <div className="import-item">
                    <div className="import-title">
                      <strong>{c.profile.name}</strong>
                      <span className={"engine-badge engine-" + c.profile.engine}>{engineSpec(c.profile.engine).label}</span>
                      {c.profile.production && <span className="tag tag-danger">PROD</span>}
                      {c.profile.ssh.enabled && <span className="tag">SSH</span>}
                      {c.duplicate && <span className="tag">{t("ya existe")}</span>}
                    </div>
                    <small>
                      {c.profile.user ? `${c.profile.user}@` : ""}
                      {c.profile.host}:{c.profile.port}
                      {c.profile.database ? ` / ${c.profile.database}` : ""}
                      {c.group ? ` · ${c.group}` : ""}
                    </small>
                    {c.notes.map((n) => (
                      <small key={n} className="import-note">
                        {noteText(n)}
                      </small>
                    ))}
                  </div>
                </label>
              </li>
            ))}
          </ul>
        )}
        {preview.skipped > 0 && (
          <p className="muted">
            {t("{n} conexiones de otros motores no se importan.", { n: preview.skipped })}
          </p>
        )}
        {error && <div className="alert alert-error">{error}</div>}
        <div className="modal-actions">
          <span className="spacer" />
          <button onClick={onClose}>{t("Cancelar")}</button>
          <button className="primary" disabled={busy || count === 0} onClick={() => void run()}>
            {t("Importar {n}", { n: count })}
          </button>
        </div>
      </div>
    </div>
  );
}

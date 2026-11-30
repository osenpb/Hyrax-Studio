import { useState } from "react";
import Icon from "./Icon";
import { t } from "../i18n";

interface Props {
  readOnly: boolean;
  production: boolean;
  database: string;
  /** Qué hay que escribir para confirmar en producción: el nombre de la base (por omisión) o la dirección del servidor. */
  target?: "database" | "server";
  onSet: (readOnly: boolean, confirm?: string) => Promise<void>;
  onError?: (message: string) => void;
}

export default function ModeChip({ readOnly, production, database, target = "database", onSet, onError }: Props) {
  const [asking, setAsking] = useState(false);
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState(false);

  const change = async (next: boolean) => {
    setBusy(true);
    try {
      await onSet(next, !next && production ? typed : undefined);
      setAsking(false);
      setTyped("");
    } catch (e) {
      onError?.(typeof e === "string" ? e : e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const confirmed = !production || typed === database;

  return (
    <>
      <button
        className={"chip " + (readOnly ? "chip-ok" : "chip-warn")}
        onClick={() => (readOnly ? setAsking(true) : void change(true))}
        disabled={busy}
        title={readOnly ? t("Clic para habilitar escritura") : t("Clic para volver a solo lectura")}
      >
        <Icon name={readOnly ? "lock" : "unlock"} size={13} />
        {readOnly ? t("Solo lectura") : t("Escritura habilitada")}
      </button>
      {production && <span className="chip chip-prod">{t("PRODUCCIÓN")}</span>}

      {asking && (
        <div className="modal-backdrop" onMouseDown={() => setAsking(false)}>
          <div className="modal small" onMouseDown={(e) => e.stopPropagation()}>
            <h2>{t("Habilitar escritura")}</h2>
            <p>
              {t("Vas a permitir escrituras en")} <strong>{database}</strong>
              {t(". Los cambios se confirman al instante y no se pueden deshacer. Volverá a solo lectura sola tras 10 minutos.")}
            </p>
            {production && (
              <>
                <div className="alert alert-error">
                  <Icon name="alert" size={15} />
                  <span>{t("Esta es una conexión de PRODUCCIÓN.")}</span>
                </div>
                <label>
                  <span>
                    {target === "server" ? t("Escribe la dirección del servidor") : t("Escribe el nombre de la base de datos")} (
                    <strong>{database}</strong>) {t("para confirmar")}
                  </span>
                  <input
                    autoFocus
                    aria-label={target === "server" ? t("Dirección del servidor para confirmar") : t("Nombre de la base para confirmar")}
                    value={typed}
                    onChange={(e) => setTyped(e.target.value)}
                  />
                </label>
              </>
            )}
            <div className="modal-actions">
              <span className="spacer" />
              <button onClick={() => setAsking(false)}>{t("Cancelar")}</button>
              <button className="danger" disabled={!confirmed || busy} onClick={() => void change(false)}>
                {t("Habilitar escritura")}
              </button>
            </div>
          </div>
        </div>
      )}
    </>
  );
}

import type { SshSettings } from "../api";
import { t } from "../i18n";

interface Props {
  hop: SshSettings;
  /** Cómo estaba guardado este servidor (para saber si ya tiene un secreto en el almacén del sistema). */
  saved: SshSettings | undefined;
  /** Sufijo para distinguir los campos de cada salto («» en el servidor final). */
  suffix?: string;
  /** Huella vista en el último intento para este servidor y todavía sin confiar. */
  unknownKey: string | null;
  onChange: <K extends keyof SshSettings>(key: K, value: SshSettings[K]) => void;
}

/**
 * Campos de un servidor SSH: el final del túnel o uno de sus saltos. Cada servidor tiene su propio usuario,
 * credenciales, huella fijada y, si se usa, su propia identidad del agente: nada se comparte entre saltos.
 */
export default function SshHopFields({ hop, saved, suffix = "", unknownKey, onChange }: Props) {
  return (
    <>
      <div className="row">
        <label className="grow">
          {t("Host SSH")}
          {suffix}
          <input value={hop.host} onChange={(e) => onChange("host", e.target.value)} />
        </label>
        <label className="port">
          {t("Puerto")}
          {suffix}
          <input type="number" value={hop.port} onChange={(e) => onChange("port", Number(e.target.value))} />
        </label>
      </div>
      <div className="row">
        <label className="grow">
          {t("Usuario SSH")}
          {suffix}
          <input value={hop.user} onChange={(e) => onChange("user", e.target.value)} />
        </label>
        {!hop.useAgent && (
          <label className="grow">
            {hop.keyPath ? t("Frase de la clave") : t("Contraseña SSH")}
            {suffix}
            <input
              type="password"
              autoComplete="off"
              value={hop.secret}
              placeholder={
                hop.clearSecret
                  ? t("Se olvidará la guardada al guardar")
                  : saved?.hasSecret
                    ? t("Guardada en el sistema (vacío = conservar)")
                    : ""
              }
              onChange={(e) => onChange("secret", e.target.value)}
            />
            {saved?.hasSecret && !hop.clearSecret && !hop.secret && (
              <button type="button" className="small" onClick={() => onChange("clearSecret", true)}>
                {t("Olvidar la guardada")}
              </button>
            )}
          </label>
        )}
      </div>
      <label className="check">
        <input type="checkbox" checked={hop.useAgent} onChange={(e) => onChange("useAgent", e.target.checked)} />
        <span>
          <strong>
            {t("Usar el agente SSH (ssh-agent de OpenSSH o Pageant)")}
            {suffix}
          </strong>
          <small>{t("La clave privada se queda en el agente: Hyrax solo le pide firmar. No se guarda ninguna clave ni contraseña SSH, y el agente no se reenvía al servidor.")}</small>
        </span>
      </label>
      {hop.useAgent ? (
        <label>
          {t("Identidad del agente (huella o comentario, opcional)")}
          {suffix}
          <input
            value={hop.agentIdentity ?? ""}
            placeholder="SHA256:… / work-laptop"
            spellCheck={false}
            onChange={(e) => onChange("agentIdentity", e.target.value.trim() === "" ? null : e.target.value)}
          />
          <small className="muted">{t("Recomendado: sin esto se ofrecen al servidor hasta 5 claves del agente, y cada intento fallido cuenta contra su límite.")}</small>
        </label>
      ) : (
        <label>
          {t("Clave privada (archivo, opcional; vacío = contraseña)")}
          {suffix}
          <input
            value={hop.keyPath ?? ""}
            placeholder={t("~/.ssh/id_ed25519 o C:\\Users\\tu\\.ssh\\id_ed25519")}
            onChange={(e) => onChange("keyPath", e.target.value.trim() === "" ? null : e.target.value)}
          />
        </label>
      )}
      <div className="ssh-fingerprint">
        {hop.fingerprint ? (
          <>
            <span>
              {t("Huella de confianza:")} <code>{hop.fingerprint}</code>
            </span>
            <button type="button" className="small" onClick={() => onChange("fingerprint", null)}>
              {t("Olvidar")}
            </button>
          </>
        ) : unknownKey ? (
          <>
            <span>
              {t("Huella del servidor:")} <code>{unknownKey}</code>
            </span>
            <button type="button" className="small primary" onClick={() => onChange("fingerprint", unknownKey)}>
              {t("Confiar en esta huella")}
            </button>
          </>
        ) : (
          <span className="muted">{t("Pulsa «Probar» para ver la huella del servidor y confiar en ella.")}</span>
        )}
      </div>
    </>
  );
}

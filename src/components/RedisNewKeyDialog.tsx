import { useState } from "react";
import { api, errorText, KV_KINDS, type KvKind } from "../api";
import { parseSeconds } from "../kv";
import { t } from "../i18n";

interface Props {
  profileId: string;
  db: number;
  /** Se creó la clave (con su nombre). */
  onCreated: (key: string) => void;
  onClose: () => void;
}

/** Cómo se llama lo que acompaña al valor en cada tipo (campo o miembro), y si hace falta. */
const NAME_LABEL: Partial<Record<KvKind, string>> = { hash: "Campo", stream: "Campo", zset: "Miembro" };

/** Crea una clave nueva de cualquier tipo con su primer elemento (y, si se quiere, su caducidad). */
export default function RedisNewKeyDialog({ profileId, db, onCreated, onClose }: Props) {
  const [key, setKey] = useState("");
  const [kind, setKind] = useState<KvKind>("string");
  const [name, setName] = useState("");
  const [value, setValue] = useState("");
  const [seconds, setSeconds] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const needsName = kind in NAME_LABEL;

  const submit = async () => {
    setBusy(true);
    setError(null);
    try {
      if (!key.trim()) throw new Error(t("Escribe el nombre de la clave."));
      const ttl = parseSeconds(seconds);
      await api.kvApply(profileId, db, key, { op: "create", kind, name: needsName ? name : null, value, seconds: ttl });
      onCreated(key);
      onClose();
    } catch (e) {
      setError(errorText(e));
      setBusy(false);
    }
  };

  return (
    <div className="modal-backdrop" onMouseDown={onClose}>
      <form
        className="modal small"
        role="dialog"
        aria-label={t("Nueva clave")}
        onMouseDown={(e) => e.stopPropagation()}
        onSubmit={(e) => {
          e.preventDefault();
          if (!busy) void submit();
        }}
      >
        <h2>{t("Nueva clave")}</h2>
        <p className="muted">{t("Se crea en la base db{n}. Si ya existe una clave con ese nombre, no se toca.", { n: db })}</p>
        <label>
          {t("Nombre de la clave")}
          <input autoFocus spellCheck={false} value={key} placeholder="user:1" onChange={(e) => setKey(e.target.value)} />
        </label>
        <label>
          {t("Tipo")}
          <select value={kind} onChange={(e) => setKind(e.target.value as KvKind)}>
            {KV_KINDS.map((k) => (
              <option key={k} value={k}>
                {k}
              </option>
            ))}
          </select>
        </label>
        {needsName && (
          <label>
            {t(NAME_LABEL[kind] ?? "Campo")}
            <input spellCheck={false} value={name} onChange={(e) => setName(e.target.value)} />
          </label>
        )}
        <label>
          {kind === "zset" ? t("Puntuación") : t("Valor")}
          {kind === "zset" ? (
            <input spellCheck={false} value={value} placeholder="0" onChange={(e) => setValue(e.target.value)} />
          ) : (
            <textarea rows={4} spellCheck={false} value={value} onChange={(e) => setValue(e.target.value)} />
          )}
        </label>
        <label>
          {t("Segundos hasta que caduque")}
          <input spellCheck={false} value={seconds} onChange={(e) => setSeconds(e.target.value)} />
          <small className="muted">{t("Vacío = sin caducidad.")}</small>
        </label>
        {error && <div className="alert alert-error">{error}</div>}
        <div className="modal-actions">
          <span className="spacer" />
          <button type="button" onClick={onClose}>
            {t("Cancelar")}
          </button>
          <button type="submit" className="primary" disabled={busy}>
            {t("Crear")}
          </button>
        </div>
      </form>
    </div>
  );
}

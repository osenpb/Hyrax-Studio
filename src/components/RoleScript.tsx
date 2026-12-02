import { useEffect, useState } from "react";
import { api, databaseOfSession, errorText } from "../api";
import { copyText } from "../clipboard";
import { t } from "../i18n";
import { readOnlyRoleScript } from "../roleScript";
import Icon from "./Icon";

/** Dentro del acceso para IA: cómo limitarlo a unos schemas, con permisos puestos en la base. */
export default function RoleScript({ session }: { session?: string }) {
  const [open, setOpen] = useState(false);
  const [schemas, setSchemas] = useState<string[] | null>(null);
  const [chosen, setChosen] = useState<Set<string>>(new Set());
  const [role, setRole] = useState("hyrax_ai");
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    if (!open || !session) return;
    let cancelled = false;
    api.listSchemas(session).then(
      (list) => !cancelled && setSchemas(list.filter((s) => !s.isSystem).map((s) => s.name)),
      (e) => !cancelled && setError(errorText(e)),
    );
    return () => {
      cancelled = true;
    };
  }, [open, session]);

  const selected = (schemas ?? []).filter((s) => chosen.has(s));
  const script = session && selected.length > 0 && role.trim() ? readOnlyRoleScript(databaseOfSession(session), role.trim(), selected) : null;

  return (
    <div className="role-script">
      <button type="button" className="ghost" aria-expanded={open} onClick={() => setOpen((v) => !v)}>
        <Icon name="chevron" size={12} /> {t("Limitar la IA a algunos schemas")}
      </button>
      {open && (
        <>
          <p className="muted">
            {t("El límite lo pone PostgreSQL: crea un usuario que solo lea esos schemas, guarda otra conexión con él y da el acceso a esa. Hyrax solo escribe el SQL; no lo ejecuta.")}
          </p>
          {!session && <p className="muted">{t("Conéctate a la base para elegir los schemas.")}</p>}
          {error && <div className="alert alert-error">{error}</div>}
          {session && !schemas && !error && <p className="muted">{t("Cargando…")}</p>}
          {schemas && (
            <>
              <div className="role-schemas">
                {schemas.map((s) => (
                  <label key={s}>
                    <input
                      type="checkbox"
                      checked={chosen.has(s)}
                      onChange={() => {
                        setCopied(false);
                        setChosen((prev) => {
                          const next = new Set(prev);
                          if (!next.delete(s)) next.add(s);
                          return next;
                        });
                      }}
                    />
                    {s}
                  </label>
                ))}
              </div>
              <label>
                <span>{t("Nombre del usuario nuevo")}</span>
                <input aria-label={t("Nombre del usuario nuevo")} value={role} spellCheck={false} autoComplete="off" onChange={(e) => setRole(e.target.value)} />
              </label>
            </>
          )}
          {script && (
            <>
              <pre aria-label={t("SQL del usuario limitado")}>{script}</pre>
              <button type="button" onClick={() => void copyText(script).then(setCopied)}>
                <Icon name="copy" size={12} /> {copied ? t("Copiado") : t("Copiar")}
              </button>
            </>
          )}
        </>
      )}
    </div>
  );
}

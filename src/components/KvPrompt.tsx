import { useState } from "react";
import { errorText } from "../api";
import { t } from "../i18n";

export interface PromptField {
  name: string;
  label: string;
  value?: string;
  multiline?: boolean;
  type?: "text" | "number" | "checkbox";
  placeholder?: string;
  /** Texto de ayuda bajo el campo. */
  hint?: string;
}

interface Props {
  title: string;
  fields: PromptField[];
  submit: string;
  /** El botón de confirmar es de los que no se pueden deshacer. */
  danger?: boolean;
  /** Párrafo previo a los campos. */
  note?: string;
  /** Valores de los campos (los de tipo `checkbox` valen "true" o "false"). Si lanza, el error se muestra y no se cierra. */
  onSubmit: (values: Record<string, string>) => Promise<void>;
  onClose: () => void;
}

/** Diálogo de uno o varios campos para las ediciones del visor de Redis. */
export default function KvPrompt({ title, fields, submit, danger, note, onSubmit, onClose }: Props) {
  const [values, setValues] = useState<Record<string, string>>(
    Object.fromEntries(fields.map((f) => [f.name, f.value ?? (f.type === "checkbox" ? "false" : "")])),
  );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const run = async () => {
    setBusy(true);
    setError(null);
    try {
      await onSubmit(values);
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
        aria-label={title}
        onMouseDown={(e) => e.stopPropagation()}
        onSubmit={(e) => {
          e.preventDefault();
          if (!busy) void run();
        }}
      >
        <h2>{title}</h2>
        {note && <p>{note}</p>}
        {fields.map((f, i) =>
          f.type === "checkbox" ? (
            <label key={f.name} className="check">
              <input
                type="checkbox"
                checked={values[f.name] === "true"}
                onChange={(e) => setValues((v) => ({ ...v, [f.name]: String(e.target.checked) }))}
              />
              <span>
                <strong>{f.label}</strong>
                {f.hint && <small>{f.hint}</small>}
              </span>
            </label>
          ) : (
            <label key={f.name}>
              {f.label}
              {f.multiline ? (
                <textarea
                  rows={8}
                  autoFocus={i === 0}
                  spellCheck={false}
                  value={values[f.name]}
                  placeholder={f.placeholder}
                  onChange={(e) => setValues((v) => ({ ...v, [f.name]: e.target.value }))}
                />
              ) : (
                <input
                  type={f.type ?? "text"}
                  autoFocus={i === 0}
                  spellCheck={false}
                  value={values[f.name]}
                  placeholder={f.placeholder}
                  onChange={(e) => setValues((v) => ({ ...v, [f.name]: e.target.value }))}
                />
              )}
              {f.hint && <small className="muted">{f.hint}</small>}
            </label>
          ),
        )}
        {error && <div className="alert alert-error">{error}</div>}
        <div className="modal-actions">
          <span className="spacer" />
          <button type="button" onClick={onClose}>
            {t("Cancelar")}
          </button>
          <button type="submit" className={danger ? "danger" : "primary"} disabled={busy}>
            {submit}
          </button>
        </div>
      </form>
    </div>
  );
}

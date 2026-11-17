import { useEffect, useState } from "react";
import { api, errorText } from "../api";
import { t } from "../i18n";

export interface SessionOption {
  key: string;
  label: string;
}

export interface CompareRequest {
  sourceId: string;
  sourceSchema: string;
  targetId: string;
  targetSchema: string;
}

interface Props {
  sessions: SessionOption[];
  initialSource?: { id: string; schema: string };
  onCompare: (req: CompareRequest) => void;
  onClose: () => void;
}

/** Lista de esquemas de usuario de una sesión (los de sistema no se comparan). */
function useSchemas(sessionId: string) {
  const [schemas, setSchemas] = useState<string[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let cancelled = false;
    setSchemas(null);
    setError(null);
    api
      .listSchemas(sessionId)
      .then((list) => !cancelled && setSchemas(list.filter((s) => !s.isSystem).map((s) => s.name)))
      .catch((e) => !cancelled && setError(errorText(e)));
    return () => {
      cancelled = true;
    };
  }, [sessionId]);
  return { schemas, error };
}

function Side(props: {
  title: string;
  hint: string;
  sessions: SessionOption[];
  session: string;
  schema: string;
  onSession: (s: string) => void;
  onSchema: (s: string) => void;
  onSchemas: (list: string[] | null) => void;
}) {
  const { schemas, error } = useSchemas(props.session);
  useEffect(() => {
    props.onSchemas(schemas);
    if (schemas && schemas.length > 0 && !schemas.includes(props.schema)) props.onSchema(schemas.includes("public") ? "public" : schemas[0]);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [schemas]);
  return (
    <fieldset className="cmp-side">
      <legend>{props.title}</legend>
      <p className="muted">{props.hint}</p>
      <label>
        {t("Conexión y base")}
        <select value={props.session} onChange={(e) => props.onSession(e.target.value)}>
          {props.sessions.map((s) => (
            <option key={s.key} value={s.key}>
              {s.label}
            </option>
          ))}
        </select>
      </label>
      <label>
        {t("Schema")}
        <select value={props.schema} onChange={(e) => props.onSchema(e.target.value)} disabled={!schemas}>
          {(schemas ?? [props.schema]).map((s) => (
            <option key={s} value={s}>
              {s}
            </option>
          ))}
        </select>
      </label>
      {error && <div className="alert alert-error">{error}</div>}
    </fieldset>
  );
}

export default function SchemaCompareDialog({ sessions, initialSource, onCompare, onClose }: Props) {
  const firstKey = sessions[0]?.key ?? "";
  const [sourceId, setSourceId] = useState(initialSource?.id ?? firstKey);
  const [sourceSchema, setSourceSchema] = useState(initialSource?.schema ?? "public");
  const [targetId, setTargetId] = useState(sessions.find((s) => s.key !== (initialSource?.id ?? firstKey))?.key ?? initialSource?.id ?? firstKey);
  const [targetSchema, setTargetSchema] = useState("public");
  const [targetSchemas, setTargetSchemas] = useState<string[] | null>(null);

  const same = sourceId === targetId && sourceSchema === targetSchema;
  const ready = !!sourceId && !!targetId && !same && targetSchemas !== null;

  return (
    <div className="modal-backdrop" onMouseDown={onClose}>
      <div
        className="modal cmp-dialog"
        role="dialog"
        aria-label={t("Comparar esquemas")}
        onMouseDown={(e) => e.stopPropagation()}
        onKeyDown={(e) => e.key === "Escape" && onClose()}
      >
        <h2>{t("Comparar esquemas")}</h2>
        <p className="muted">{t("Se calcula qué hay que cambiar en el destino para que quede igual que el origen. Solo se lee: el script lo ejecutas tú.")}</p>
        <div className="cmp-sides">
          <Side
            title={t("Origen (lo que se quiere)")}
            hint={t("Su estructura es el modelo.")}
            sessions={sessions}
            session={sourceId}
            schema={sourceSchema}
            onSession={setSourceId}
            onSchema={setSourceSchema}
            onSchemas={() => undefined}
          />
          <Side
            title={t("Destino (lo que se modifica)")}
            hint={t("El script se escribe para ejecutarse aquí.")}
            sessions={sessions}
            session={targetId}
            schema={targetSchema}
            onSession={setTargetId}
            onSchema={setTargetSchema}
            onSchemas={setTargetSchemas}
          />
        </div>
        {same && <div className="alert alert-warn">{t("El origen y el destino son el mismo esquema.")}</div>}
        <div className="modal-actions">
          <button className="ghost" onClick={onClose}>
            {t("Cancelar")}
          </button>
          <button className="primary" disabled={!ready} onClick={() => onCompare({ sourceId, sourceSchema, targetId, targetSchema })}>
            {t("Comparar")}
          </button>
        </div>
      </div>
    </div>
  );
}

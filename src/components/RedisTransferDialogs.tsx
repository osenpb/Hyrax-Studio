import { useEffect, useState } from "react";
import { api, errorText, type KvExported, type KvImportPreview, type KvKind } from "../api";
import { formatBytes } from "../kv";
import { translateBackend } from "../i18n/backend";
import Icon from "./Icon";
import ModeChip from "./ModeChip";
import { t } from "../i18n";

interface ExportProps {
  profileId: string;
  db: number;
  /** Patrón `MATCH` (vacío = todas las claves de la base). */
  pattern: string;
  kind: KvKind | null;
  onClose: () => void;
}

const stamp = () => new Date().toISOString().slice(0, 19).replace(/[:T]/g, "-");

/** Lee las claves que coinciden y deja guardarlas como JSON: nada se escribe en Redis. */
export function RedisExportDialog({ profileId, db, pattern, kind, onClose }: ExportProps) {
  const [result, setResult] = useState<KvExported | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let cancelled = false;
    api
      .kvExport(profileId, db, pattern, kind)
      .then((r) => !cancelled && setResult(r))
      .catch((e) => !cancelled && setError(errorText(e)));
    return () => {
      cancelled = true;
    };
  }, [profileId, db, pattern, kind]);

  const save = async () => {
    if (!result) return;
    setBusy(true);
    setError(null);
    try {
      const file = await api.saveTextFile(result.json, `redis-db${db}-${stamp()}.json`, null);
      if (file) setSaved(file.name);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="modal-backdrop" onMouseDown={onClose}>
      <div className="modal small" role="dialog" aria-label={t("Exportar claves")} onMouseDown={(e) => e.stopPropagation()}>
        <h2>{t("Exportar claves")}</h2>
        <p>
          {t("Base")} <strong>db{db}</strong> · {t("patrón")} <code>{pattern || "*"}</code>
          {kind && (
            <>
              {" "}
              · {t("tipo")} <code>{kind}</code>
            </>
          )}
        </p>
        {!result && !error && <p className="muted">{t("Leyendo las claves…")}</p>}
        {result && (
          <>
            <p>{t("{n} claves ({size}) listas para guardar.", { n: result.exported.toLocaleString(), size: formatBytes(result.bytes) ?? "" })}</p>
            <p className="muted">{t("Archivo JSON legible: cada clave con su tipo, valor y caducidad. Los nombres y valores que no son texto van en hexadecimal.")}</p>
            {result.truncated && (
              <div className="alert alert-warn">
                <Icon name="alert" size={15} />
                <span>{t("Se llegó a un tope (claves, tamaño o recorrido): faltan claves. Afina el patrón y exporta por partes.")}</span>
              </div>
            )}
            {result.skipped.length > 0 && (
              <div className="alert alert-warn">
                <Icon name="alert" size={15} />
                <span>
                  {t("{n} claves se omitieron:", { n: result.skipped.length })}{" "}
                  {result.skipped
                    .slice(0, 5)
                    .map((s) => `${s.key} (${translateBackend(s.reason)})`)
                    .join("; ")}
                  {result.skipped.length > 5 ? "…" : ""}
                </span>
              </div>
            )}
            {saved && <p className="muted">{t("Guardado en {name}.", { name: saved })}</p>}
          </>
        )}
        {error && (
          <div className="alert alert-error">
            <Icon name="alert" size={15} />
            <span>{error}</span>
          </div>
        )}
        <div className="modal-actions">
          <span className="spacer" />
          <button onClick={onClose}>{t("Cerrar")}</button>
          <button className="primary" disabled={!result || result.exported === 0 || busy} onClick={() => void save()}>
            <Icon name="save" size={13} /> {t("Guardar…")}
          </button>
        </div>
      </div>
    </div>
  );
}

interface ImportProps {
  profileId: string;
  db: number;
  production: boolean;
  serverLabel: string;
  readOnly: boolean;
  onSetReadOnly: (readOnly: boolean, confirm?: string) => Promise<void>;
  onClose: () => void;
  onImported: (imported: number) => void;
}

/** Elige un archivo exportado, muestra qué traería (y cuántas claves ya existen) y lo importa con la escritura habilitada. */
export function RedisImportDialog({ profileId, db, production, serverLabel, readOnly, onSetReadOnly, onClose, onImported }: ImportProps) {
  const [file, setFile] = useState<{ name: string; content: string } | null>(null);
  const [preview, setPreview] = useState<KvImportPreview | null>(null);
  const [mode, setMode] = useState<"skip" | "overwrite">("skip");
  const [typed, setTyped] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState<{ imported: number; skippedExisting: number } | null>(null);

  const choose = async () => {
    setError(null);
    setPreview(null);
    setFile(null);
    setDone(null);
    try {
      const opened = await api.openTextFile("data");
      if (!opened) return;
      setFile({ name: opened.name, content: opened.content });
      setPreview(await api.kvImportPreview(profileId, db, opened.content));
    } catch (e) {
      setError(errorText(e));
    }
  };

  // El selector de archivo se abre solo al empezar.
  useEffect(() => {
    void choose();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const wanted = preview ? `importar ${preview.valid}` : "";
  const ready = !!preview && preview.valid > 0 && !readOnly && (!production || typed.trim() === wanted) && !busy && !done;

  const run = async () => {
    if (!file || !preview) return;
    setBusy(true);
    setError(null);
    try {
      const result = await api.kvImport(profileId, db, file.content, mode, production ? typed.trim() : undefined);
      setDone(result);
      onImported(result.imported);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="modal-backdrop" onMouseDown={onClose}>
      <div className="modal small" role="dialog" aria-label={t("Importar claves")} onMouseDown={(e) => e.stopPropagation()}>
        <h2>{t("Importar claves")}</h2>
        <p>
          {t("Destino")}: <strong>db{db}</strong>
          {file && (
            <>
              {" "}
              · {t("archivo")} <code>{file.name}</code>
            </>
          )}
        </p>
        <div className="toolbar">
          <ModeChip readOnly={readOnly} production={production} database={serverLabel} target="server" onSet={onSetReadOnly} onError={setError} />
          <span className="spacer" />
          <button onClick={() => void choose()} disabled={busy}>
            {t("Elegir otro archivo…")}
          </button>
        </div>
        {!preview && !error && <p className="muted">{t("Elige un archivo exportado por Hyrax…")}</p>}
        {preview && (
          <>
            <p>
              {t("{n} claves válidas de {total}.", { n: preview.valid, total: preview.keys })} {preview.by_type.map(([k, n]) => `${k}: ${n}`).join(" · ")}
            </p>
            <p>
              {preview.existing > 0
                ? t("{n} ya existen en esta base.", { n: preview.existing })
                : t("Ninguna existe todavía en esta base.")}
            </p>
            {preview.invalid.length > 0 && (
              <div className="alert alert-warn">
                <Icon name="alert" size={15} />
                <span>
                  {t("{n} entradas no se pueden importar:", { n: preview.invalid.length })}{" "}
                  {preview.invalid
                    .slice(0, 4)
                    .map((s) => `${s.key} (${translateBackend(s.reason)})`)
                    .join("; ")}
                  {preview.invalid.length > 4 ? "…" : ""}
                </span>
              </div>
            )}
            <fieldset className="kv-mode" disabled={busy || !!done}>
              <label className="check">
                <input type="radio" name="import-mode" checked={mode === "skip"} onChange={() => setMode("skip")} />
                <span>
                  <strong>{t("No pisar las que ya existen")}</strong>
                  <small>{t("Se importan solo las claves nuevas.")}</small>
                </span>
              </label>
              <label className="check">
                <input type="radio" name="import-mode" checked={mode === "overwrite"} onChange={() => setMode("overwrite")} />
                <span>
                  <strong>{t("Reemplazar las que ya existen")}</strong>
                  <small>{t("La clave existente se borra entera, aunque sea de otro tipo, y se crea la del archivo.")}</small>
                </span>
              </label>
            </fieldset>
            {readOnly && preview.valid > 0 && <p className="muted">{t("Habilita la escritura para importar.")}</p>}
            {production && preview.valid > 0 && (
              <label>
                <span>
                  {t("Producción: escribe")} <strong>{wanted}</strong> {t("para confirmar")}
                </span>
                <input aria-label={t("Confirmación de la importación")} value={typed} onChange={(e) => setTyped(e.target.value)} spellCheck={false} />
              </label>
            )}
          </>
        )}
        {done && (
          <p role="status">
            {t("Se importaron {n} claves.", { n: done.imported })}
            {done.skippedExisting > 0 ? " " + t("{n} ya existían y no se tocaron.", { n: done.skippedExisting }) : ""}
          </p>
        )}
        {error && (
          <div className="alert alert-error">
            <Icon name="alert" size={15} />
            <span>{error}</span>
          </div>
        )}
        <div className="modal-actions">
          <span className="spacer" />
          <button onClick={onClose}>{done ? t("Cerrar") : t("Cancelar")}</button>
          <button className={mode === "overwrite" ? "danger" : "primary"} disabled={!ready} onClick={() => void run()}>
            {preview && preview.valid > 0 ? t("Importar {n} claves", { n: preview.valid }) : t("Importar")}
          </button>
        </div>
      </div>
    </div>
  );
}

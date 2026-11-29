import { useState, type ReactNode } from "react";
import { api, errorText, type MongoImportFormat, type MongoImportReport, type MongoManyPreview } from "../api";
import Icon from "./Icon";
import { t } from "../i18n";

interface Target {
  profileId: string;
  database: string;
  collection: string;
  production: boolean;
}

/** Marco común: título, cuerpo, confirmación de producción y botones. */
function Shell({
  title,
  production,
  database,
  typed,
  onTyped,
  error,
  busy,
  onClose,
  children,
  actions,
}: {
  title: string;
  production: boolean;
  database: string;
  typed: string;
  onTyped: (v: string) => void;
  error: string | null;
  busy: boolean;
  onClose: () => void;
  children: ReactNode;
  actions: ReactNode;
}) {
  return (
    <div className="modal-backdrop" onMouseDown={() => !busy && onClose()}>
      <div className="modal mongo-write-dialog" role="dialog" aria-label={title} onMouseDown={(e) => e.stopPropagation()}>
        <h2>{title}</h2>
        {children}
        {production && (
          <label>
            <span>
              {t("Conexión de PRODUCCIÓN: escribe el nombre de la base de datos")} (<strong>{database}</strong>) {t("para confirmar")}
            </span>
            <input aria-label={t("Nombre de la base para confirmar")} value={typed} autoComplete="off" onChange={(e) => onTyped(e.target.value)} />
          </label>
        )}
        {error && <div className="alert alert-error">{error}</div>}
        <div className="modal-actions">
          <span className="spacer" />
          <button onClick={onClose} disabled={busy}>
            {t("Cancelar")}
          </button>
          {actions}
        </div>
      </div>
    </div>
  );
}

function useRunner() {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const run = async (work: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await work();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return { busy, error, setError, run };
}

/** Insertar un documento nuevo o editar uno: el texto es JSON extendido; al editar se compara con el original. */
export function DocumentDialog({
  target,
  original,
  initial,
  onDone,
  onClose,
}: {
  target: Target;
  /** Documento tal como se cargó (JSON extendido) si se edita; sin él se inserta. */
  original: string | null;
  initial: string;
  onDone: (message: string) => void;
  onClose: () => void;
}) {
  const [text, setText] = useState(initial);
  const [typed, setTyped] = useState("");
  const { busy, error, run } = useRunner();
  const confirm = target.production ? typed : "";
  const ready = !busy && text.trim() !== "" && (!target.production || typed === target.database);
  const submit = () =>
    run(async () => {
      const message =
        original === null
          ? await api.mongoInsert(target.profileId, target.database, target.collection, [text], confirm)
          : await api.mongoReplace(target.profileId, target.database, target.collection, original, text, confirm);
      onDone(message);
    });
  return (
    <Shell
      title={original === null ? t("Insertar documento") : t("Editar documento")}
      {...target}
      typed={typed}
      onTyped={setTyped}
      error={error}
      busy={busy}
      onClose={onClose}
      actions={
        <button className="primary" disabled={!ready} onClick={() => void submit()}>
          {original === null ? t("Insertar") : t("Guardar cambios")}
        </button>
      }
    >
      <p className="muted">
        {original === null
          ? t("JSON extendido: {\"$oid\": …}, {\"$date\": …}, {\"$numberLong\": …} conservan los tipos BSON. Sin _id, MongoDB crea uno.")
          : t("Se reemplaza el documento entero. Si otra persona lo cambió desde que se cargó, no se aplica nada.")}
      </p>
      <textarea
        className="mongo-doc-editor"
        rows={16}
        spellCheck={false}
        aria-label={t("Documento")}
        value={text}
        onChange={(e) => setText(e.target.value)}
      />
    </Shell>
  );
}

/** Confirmar el borrado de un documento. */
export function DeleteDocumentDialog({
  target,
  original,
  onDone,
  onClose,
}: {
  target: Target;
  original: string;
  onDone: (message: string) => void;
  onClose: () => void;
}) {
  const [typed, setTyped] = useState("");
  const { busy, error, run } = useRunner();
  return (
    <Shell
      title={t("Eliminar documento")}
      {...target}
      typed={typed}
      onTyped={setTyped}
      error={error}
      busy={busy}
      onClose={onClose}
      actions={
        <button
          className="danger"
          disabled={busy || (target.production && typed !== target.database)}
          onClick={() =>
            void run(async () => onDone(await api.mongoDelete(target.profileId, target.database, target.collection, original, target.production ? typed : "")))
          }
        >
          {t("Eliminar")}
        </button>
      }
    >
      <p>{t("Se elimina este documento. No se puede deshacer.")}</p>
      <pre className="sql-preview">{original.length > 600 ? original.slice(0, 600) + "…" : original}</pre>
    </Shell>
  );
}

/** Borrar o actualizar todos los documentos que coinciden con el filtro, con vista previa del recuento. */
export function ManyDialog({
  target,
  kind,
  filter,
  onDone,
  onClose,
}: {
  target: Target;
  kind: "delete" | "update";
  /** Filtro aplicado en la pestaña (JSON extendido; vacío = toda la colección). */
  filter: string;
  onDone: (message: string) => void;
  onClose: () => void;
}) {
  const [update, setUpdate] = useState('{ "$set": { "campo": "valor" } }');
  const [preview, setPreview] = useState<MongoManyPreview | null>(null);
  const [typed, setTyped] = useState("");
  const [all, setAll] = useState("");
  const { busy, error, run } = useRunner();
  const everything = filter.trim() === "" || filter.trim() === "{}";
  const ready =
    preview !== null &&
    preview.matching > 0 &&
    !busy &&
    (!target.production || typed === target.database) &&
    (!everything || all === target.collection);
  const check = () =>
    run(async () => {
      setPreview(await api.mongoPreviewMany(target.profileId, target.database, target.collection, filter));
    });
  const apply = () =>
    run(async () => {
      const confirm = target.production ? typed : "";
      const m = preview!.matching;
      onDone(
        kind === "delete"
          ? await api.mongoDeleteMany(target.profileId, target.database, target.collection, filter, m, confirm, all)
          : await api.mongoUpdateMany(target.profileId, target.database, target.collection, filter, update, m, confirm, all),
      );
    });
  return (
    <Shell
      title={kind === "delete" ? t("Eliminar los documentos que coinciden") : t("Actualizar los documentos que coinciden")}
      {...target}
      typed={typed}
      onTyped={setTyped}
      error={error}
      busy={busy}
      onClose={onClose}
      actions={
        <button className={kind === "delete" ? "danger" : "primary"} disabled={!ready} onClick={() => void apply()}>
          {kind === "delete" ? t("Eliminar") : t("Actualizar")}
        </button>
      }
    >
      <div className="muted">{t("Filtro:")}</div>
      <pre className="sql-preview">{everything ? t("(sin filtro: toda la colección)") : filter}</pre>
      {kind === "update" && (
        <label>
          <span>{t("Actualización (solo operadores como $set, $inc, $unset)")}</span>
          <textarea rows={4} spellCheck={false} aria-label={t("Actualización")} value={update} onChange={(e) => { setUpdate(e.target.value); }} />
        </label>
      )}
      <div className="row">
        <button onClick={() => void check()} disabled={busy}>
          <Icon name="search" size={12} /> {t("Vista previa")}
        </button>
        {preview && (
          <strong>
            {preview.matching === 1 ? t("1 documento coincide") : t("{n} documentos coinciden", { n: preview.matching.toLocaleString() })}
          </strong>
        )}
      </div>
      {preview && preview.sample.length > 0 && <pre className="sql-preview">{preview.sample.join("\n")}</pre>}
      {everything && (
        <label>
          <span>
            {t("Sin filtro afecta a toda la colección: escribe su nombre")} (<strong>{target.collection}</strong>)
          </span>
          <input aria-label={t("Nombre de la colección para confirmar")} value={all} autoComplete="off" onChange={(e) => setAll(e.target.value)} />
        </label>
      )}
    </Shell>
  );
}

const FORMAT_OF: Record<string, MongoImportFormat> = { csv: "csv", json: "json", ndjson: "ndjson", jsonl: "ndjson" };

/** Importar un archivo NDJSON, JSON o CSV, con un ensayo que cuenta qué pasaría antes de escribir. */
export function ImportDialog({ target, onDone, onClose }: { target: Target; onDone: (message: string) => void; onClose: () => void }) {
  const [file, setFile] = useState<{ name: string; content: string } | null>(null);
  const [format, setFormat] = useState<MongoImportFormat>("ndjson");
  const [detect, setDetect] = useState(true);
  const [report, setReport] = useState<MongoImportReport | null>(null);
  const [typed, setTyped] = useState("");
  const { busy, error, setError, run } = useRunner();
  const pick = () =>
    run(async () => {
      const opened = await api.openTextFile("data");
      if (!opened) return;
      const ext = opened.name.split(".").pop()?.toLowerCase() ?? "";
      setFile({ name: opened.name, content: opened.content });
      setFormat(FORMAT_OF[ext] ?? (opened.content.trimStart().startsWith("[") ? "json" : "ndjson"));
      setReport(null);
      setError(null);
    });
  const go = (dryRun: boolean) =>
    run(async () => {
      const r = await api.mongoImport(target.profileId, target.database, target.collection, file!.content, format, detect, dryRun, target.production ? typed : "");
      setReport(r);
      if (!dryRun) onDone(t("Se importaron {n} documentos ({d} omitidos por _id repetido)", { n: r.inserted.toLocaleString(), d: r.duplicates.toLocaleString() }));
    });
  const ready = file !== null && !busy;
  return (
    <Shell
      title={t("Importar documentos")}
      {...target}
      typed={typed}
      onTyped={setTyped}
      error={error}
      busy={busy}
      onClose={onClose}
      actions={
        <>
          <button disabled={!ready} onClick={() => void go(true)}>
            {t("Ensayo (no escribe)")}
          </button>
          <button className="primary" disabled={!ready || report === null || report.new === 0 || (target.production && typed !== target.database)} onClick={() => void go(false)}>
            {t("Importar")}
          </button>
        </>
      }
    >
      <p className="muted">
        {t("NDJSON (un documento por línea), JSON (objeto o arreglo) o CSV con encabezado. Sin transacción: los documentos con un _id que ya existe se omiten y el resto se inserta. Haz primero el ensayo.")}
      </p>
      <div className="row">
        <button onClick={() => void pick()} disabled={busy}>
          <Icon name="folder" size={12} /> {t("Elegir archivo…")}
        </button>
        <span className="muted grow">{file ? file.name : t("Ningún archivo")}</span>
        <select aria-label={t("Formato")} value={format} onChange={(e) => { setFormat(e.target.value as MongoImportFormat); setReport(null); }}>
          <option value="ndjson">NDJSON</option>
          <option value="json">JSON</option>
          <option value="csv">CSV</option>
        </select>
      </div>
      {format === "csv" && (
        <label className="check">
          <input type="checkbox" checked={detect} onChange={(e) => { setDetect(e.target.checked); setReport(null); }} />
          <span>{t("Detectar números, true/false y vacíos (si no, todo es texto)")}</span>
        </label>
      )}
      {report && (
        <div className="alert alert-ok">
          <span>
            {report.dryRun
              ? t("Ensayo: {total} documentos; se insertarían {new}; se omitirían {d} por _id repetido.", {
                  total: report.total.toLocaleString(),
                  new: report.new.toLocaleString(),
                  d: report.duplicates.toLocaleString(),
                })
              : t("Insertados {n} de {total}.", { n: report.inserted.toLocaleString(), total: report.total.toLocaleString() })}
          </span>
        </div>
      )}
      {report && report.errors.length > 0 && <pre className="sql-preview">{report.errors.join("\n")}</pre>}
      {report && report.sample.length > 0 && <pre className="sql-preview">{report.sample.join("\n")}</pre>}
    </Shell>
  );
}

/** Crear un índice. */
export function IndexDialog({ target, onDone, onClose }: { target: Target; onDone: (message: string) => void; onClose: () => void }) {
  const [keys, setKeys] = useState('{ "campo": 1 }');
  const [name, setName] = useState("");
  const [unique, setUnique] = useState(false);
  const [sparse, setSparse] = useState(false);
  const [ttl, setTtl] = useState("");
  const [partial, setPartial] = useState("");
  const [typed, setTyped] = useState("");
  const { busy, error, run } = useRunner();
  const ready = !busy && keys.trim() !== "" && (!target.production || typed === target.database);
  return (
    <Shell
      title={t("Crear índice")}
      {...target}
      typed={typed}
      onTyped={setTyped}
      error={error}
      busy={busy}
      onClose={onClose}
      actions={
        <button
          className="primary"
          disabled={!ready}
          onClick={() =>
            void run(async () =>
              onDone(
                await api.mongoCreateIndex(
                  target.profileId,
                  target.database,
                  target.collection,
                  {
                    keys,
                    name: name.trim() || null,
                    unique,
                    sparse,
                    ttlSeconds: ttl.trim() === "" ? null : Number(ttl),
                    partialFilter: partial.trim() || null,
                  },
                  target.production ? typed : "",
                ),
              ),
            )
          }
        >
          {t("Crear índice")}
        </button>
      }
    >
      <p className="muted">{t("En una colección grande construir un índice puede tardar y consumir recursos del servidor.")}</p>
      <label>
        <span>{t("Claves (1 ascendente, -1 descendente, \"text\", \"2dsphere\", \"hashed\")")}</span>
        <input aria-label={t("Claves del índice")} value={keys} spellCheck={false} onChange={(e) => setKeys(e.target.value)} />
      </label>
      <div className="row">
        <label className="grow">
          <span>{t("Nombre (opcional)")}</span>
          <input aria-label={t("Nombre del índice")} value={name} onChange={(e) => setName(e.target.value)} />
        </label>
        <label className="port">
          <span>TTL (s)</span>
          <input aria-label="TTL" value={ttl} inputMode="numeric" onChange={(e) => setTtl(e.target.value.replace(/\D/g, ""))} />
        </label>
      </div>
      <div className="row">
        <label className="check">
          <input type="checkbox" checked={unique} onChange={(e) => setUnique(e.target.checked)} />
          <span>{t("Único")}</span>
        </label>
        <label className="check">
          <input type="checkbox" checked={sparse} onChange={(e) => setSparse(e.target.checked)} />
          <span>Sparse</span>
        </label>
      </div>
      <label>
        <span>{t("Filtro parcial (opcional, JSON)")}</span>
        <input aria-label={t("Filtro parcial")} value={partial} spellCheck={false} onChange={(e) => setPartial(e.target.value)} />
      </label>
    </Shell>
  );
}

/** Eliminar una colección o una base: se escribe su nombre; en producción, además, el de la base. */
export function DropMongoDialog({
  target,
  what,
  onDone,
  onClose,
}: {
  target: Target;
  /** `collection` elimina `target.collection`; `database` elimina `target.database`. */
  what: "collection" | "database";
  onDone: (message: string) => void;
  onClose: () => void;
}) {
  const name = what === "collection" ? target.collection : target.database;
  const [typed, setTyped] = useState("");
  const [prod, setProd] = useState("");
  const { busy, error, run } = useRunner();
  const ready = typed === name && !busy && (!target.production || what === "database" || prod === target.database);
  return (
    <Shell
      title={what === "collection" ? t("Eliminar colección") : t("Eliminar base de datos")}
      {...target}
      production={target.production && what === "collection"}
      typed={prod}
      onTyped={setProd}
      error={error}
      busy={busy}
      onClose={onClose}
      actions={
        <button
          className="danger"
          disabled={!ready}
          onClick={() =>
            void run(async () =>
              onDone(
                what === "collection"
                  ? await api.mongoDropCollection(target.profileId, target.database, target.collection, typed, target.production ? prod : "")
                  : await api.mongoDropDatabase(target.profileId, target.database, typed),
              ),
            )
          }
        >
          {t("Eliminar")}
        </button>
      }
    >
      <div className="alert alert-error">
        <Icon name="alert" size={14} />
        <span>{t("Se eliminan también sus datos e índices. No se puede deshacer.")}</span>
      </div>
      <pre className="sql-preview">{what === "collection" ? `db.${name}.drop()` : "db.dropDatabase()"}</pre>
      <label>
        <span>
          {t("Escribe")} <strong>{name}</strong> {t("para confirmar")}
        </span>
        <input autoFocus aria-label={t("Escribe el nombre para confirmar")} value={typed} autoComplete="off" onChange={(e) => setTyped(e.target.value)} />
      </label>
    </Shell>
  );
}

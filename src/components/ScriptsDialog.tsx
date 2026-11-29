import { useCallback, useEffect, useState } from "react";
import { api, errorText, type ScriptInfo } from "../api";
import {
  loadSnippets,
  MAX_SNIPPETS,
  removeSnippet,
  saveSnippets,
  snippetProblem,
  upsertSnippet,
  type UserSnippet,
} from "../userSnippets";
import Icon from "./Icon";
import { t } from "../i18n";

interface Props {
  /** Texto del editor, para guardarlo como script. */
  currentText: string;
  /** Nombre sugerido para guardar (el del archivo abierto, si lo hay). */
  suggestedName: string;
  onOpen: (name: string, content: string) => void;
  onClose: () => void;
}

const sizeText = (bytes: number) => (bytes < 1024 ? `${bytes} B` : `${(bytes / 1024).toFixed(1)} KB`);

export default function ScriptsDialog({ currentText, suggestedName, onOpen, onClose }: Props) {
  const [tab, setTab] = useState<"scripts" | "snippets">("scripts");
  const [dir, setDir] = useState<string | null | undefined>(undefined);
  const [scripts, setScripts] = useState<ScriptInfo[]>([]);
  const [filter, setFilter] = useState("");
  const [name, setName] = useState(suggestedName.replace(/\.sql$/i, ""));
  const [overwrite, setOverwrite] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const [snippets, setSnippets] = useState<UserSnippet[]>(() => loadSnippets());
  const [draft, setDraft] = useState<UserSnippet>({ abbr: "", description: "", template: "" });
  const [editing, setEditing] = useState<string | undefined>(undefined);

  const reload = useCallback(async () => {
    try {
      const d = await api.getScriptsDir();
      setDir(d);
      setScripts(d ? await api.listScripts() : []);
    } catch (e) {
      setError(errorText(e));
    }
  }, []);

  useEffect(() => {
    void reload();
  }, [reload]);

  const guard = async (work: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await work();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const choose = () =>
    guard(async () => {
      const d = await api.chooseScriptsDir();
      if (d) await reload();
    });

  const open = (script: ScriptInfo) =>
    guard(async () => {
      const content = await api.readScript(script.name);
      onOpen(script.name, content);
      onClose();
    });

  const save = () =>
    guard(async () => {
      try {
        const saved = await api.writeScript(name, currentText, overwrite);
        setNotice(t("Guardado como {name}", { name: saved }));
        setOverwrite(false);
        await reload();
      } catch (e) {
        if (/ya existe|already exists/i.test(errorText(e))) setOverwrite(true);
        throw e;
      }
    });

  const remove = (script: ScriptInfo) =>
    guard(async () => {
      await api.deleteScript(script.name);
      setConfirmDelete(null);
      await reload();
    });

  const shown = scripts.filter((s) => s.name.toLowerCase().includes(filter.trim().toLowerCase()));
  const problem = snippetProblem(draft);

  const saveSnippet = () => {
    if (problem) return;
    const next = upsertSnippet(snippets, draft, editing);
    saveSnippets(next);
    setSnippets(next);
    setDraft({ abbr: "", description: "", template: "" });
    setEditing(undefined);
  };

  return (
    <div className="modal-backdrop" onMouseDown={onClose}>
      <div className="modal scripts-dialog" role="dialog" aria-label={t("Scripts y plantillas")} onMouseDown={(e) => e.stopPropagation()}>
        <div className="segmented">
          <button className={tab === "scripts" ? "active" : ""} onClick={() => setTab("scripts")}>
            <Icon name="folder" size={12} /> {t("Scripts")}
          </button>
          <button className={tab === "snippets" ? "active" : ""} onClick={() => setTab("snippets")}>
            <Icon name="code" size={12} /> {t("Plantillas propias")}
          </button>
        </div>

        {error && <div className="alert alert-error">{error}</div>}
        {notice && <div className="alert alert-ok">{notice}</div>}

        {tab === "scripts" && (
          <>
            <div className="row">
              <span className="muted grow" title={dir ?? ""}>
                {dir === undefined ? t("Cargando…") : dir ? dir : t("Todavía no hay una carpeta de scripts.")}
              </span>
              <button onClick={() => void choose()} disabled={busy}>
                <Icon name="folder" size={12} /> {dir ? t("Cambiar carpeta…") : t("Elegir carpeta…")}
              </button>
            </div>
            {dir && (
              <>
                <div className="row">
                  <input
                    className="grow"
                    placeholder={t("Nombre del script")}
                    aria-label={t("Nombre del script")}
                    value={name}
                    onChange={(e) => {
                      setName(e.target.value);
                      setOverwrite(false);
                    }}
                    onKeyDown={(e) => e.key === "Enter" && name.trim() && void save()}
                  />
                  <button className={overwrite ? "danger" : "primary"} disabled={busy || !name.trim()} onClick={() => void save()}>
                    <Icon name="save" size={12} /> {overwrite ? t("Reemplazar") : t("Guardar aquí")}
                  </button>
                </div>
                <input
                  placeholder={t("Buscar script…")}
                  aria-label={t("Buscar script…")}
                  value={filter}
                  onChange={(e) => setFilter(e.target.value)}
                />
                <div className="history-list scripts-list">
                  {shown.length === 0 && <div className="history-empty">{scripts.length === 0 ? t("La carpeta no tiene scripts .sql.") : t("Ningún script coincide.")}</div>}
                  {shown.map((s) => (
                    <div key={s.name} className="history-item script-row">
                      <button className="link" onClick={() => void open(s)} disabled={busy} title={t("Cargar en el editor")}>
                        <Icon name="file" size={12} /> <code>{s.name}</code>
                      </button>
                      <span className="muted when">
                        {sizeText(s.size)}
                        {s.modified > 0 ? ` · ${new Date(s.modified).toLocaleDateString()}` : ""}
                      </span>
                      {confirmDelete === s.name ? (
                        <>
                          <button className="small danger" disabled={busy} onClick={() => void remove(s)}>
                            {t("Borrar")}
                          </button>
                          <button className="small" onClick={() => setConfirmDelete(null)}>
                            {t("Cancelar")}
                          </button>
                        </>
                      ) : (
                        <button className="ghost icon-btn" aria-label={t("Borrar {name}", { name: s.name })} onClick={() => setConfirmDelete(s.name)}>
                          <Icon name="trash" size={12} />
                        </button>
                      )}
                    </div>
                  ))}
                </div>
              </>
            )}
          </>
        )}

        {tab === "snippets" && (
          <>
            <p className="muted">
              {t("Escribe la abreviatura en el editor y pulsa Enter o Tab. En la plantilla, {campo} marca un campo a rellenar; Tab salta al siguiente.", {
                campo: "$" + "{" + t("nombre") + "}",
              })}
            </p>
            <div className="history-list scripts-list">
              {snippets.length === 0 && <div className="history-empty">{t("Todavía no hay plantillas propias.")}</div>}
              {snippets.map((s) => (
                <div key={s.abbr} className="history-item script-row">
                  <button
                    className="link"
                    title={s.template}
                    onClick={() => {
                      setDraft(s);
                      setEditing(s.abbr);
                    }}
                  >
                    <code>{s.abbr}</code> <span className="muted">{s.description}</span>
                  </button>
                  <button
                    className="ghost icon-btn"
                    aria-label={t("Borrar {name}", { name: s.abbr })}
                    onClick={() => {
                      const next = removeSnippet(snippets, s.abbr);
                      saveSnippets(next);
                      setSnippets(next);
                      if (editing === s.abbr) {
                        setDraft({ abbr: "", description: "", template: "" });
                        setEditing(undefined);
                      }
                    }}
                  >
                    <Icon name="trash" size={12} />
                  </button>
                </div>
              ))}
            </div>
            <div className="row">
              <input
                className="port"
                placeholder={t("Abreviatura")}
                aria-label={t("Abreviatura")}
                value={draft.abbr}
                onChange={(e) => setDraft({ ...draft, abbr: e.target.value })}
              />
              <input
                className="grow"
                placeholder={t("Descripción (opcional)")}
                aria-label={t("Descripción (opcional)")}
                value={draft.description}
                onChange={(e) => setDraft({ ...draft, description: e.target.value })}
              />
            </div>
            <textarea
              rows={5}
              spellCheck={false}
              placeholder={"SELECT ${columnas}\nFROM ${tabla}\nWHERE ${condicion};"}
              aria-label={t("Plantilla")}
              value={draft.template}
              onChange={(e) => setDraft({ ...draft, template: e.target.value })}
            />
            {draft.abbr !== "" && problem === "abbr" && (
              <div className="alert alert-warn">{t("La abreviatura son letras, números y guion bajo (máximo 24), y no empieza por número.")}</div>
            )}
            {snippets.length >= MAX_SNIPPETS && editing === undefined && <div className="alert alert-warn">{t("Se alcanzó el máximo de plantillas.")}</div>}
            <div className="row">
              <span className="spacer" />
              {editing !== undefined && (
                <button
                  onClick={() => {
                    setDraft({ abbr: "", description: "", template: "" });
                    setEditing(undefined);
                  }}
                >
                  {t("Cancelar")}
                </button>
              )}
              <button className="primary" disabled={problem !== null || (snippets.length >= MAX_SNIPPETS && editing === undefined)} onClick={saveSnippet}>
                {editing !== undefined ? t("Guardar cambios") : t("Añadir plantilla")}
              </button>
            </div>
          </>
        )}

        <div className="modal-actions">
          <span className="spacer" />
          <button onClick={onClose}>{t("Cerrar")}</button>
        </div>
      </div>
    </div>
  );
}

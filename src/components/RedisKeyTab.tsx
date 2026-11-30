import { useCallback, useEffect, useState, type ReactNode } from "react";
import { api, errorText, type KvKeyInfo, type KvMutation, type KvValue } from "../api";
import { copyText } from "../clipboard";
import { formatBytes, formatTtl, parseFieldLines, parseSeconds } from "../kv";
import Icon from "./Icon";
import KvPrompt, { type PromptField } from "./KvPrompt";
import ModeChip from "./ModeChip";
import { t } from "../i18n";

interface Props {
  profileId: string;
  db: number;
  keyName: string;
  production: boolean;
  /** Lo que hay que escribir para confirmar en producción (`host:puerto`). */
  serverLabel: string;
  /** La conexión está en solo lectura (la escritura se habilita por 10 minutos). */
  readOnly: boolean;
  onSetReadOnly: (readOnly: boolean, confirm?: string) => Promise<void>;
  /** La clave se eliminó desde este visor. */
  onDeleted?: () => void;
}

const PAGE = 100;

interface Dialog {
  title: string;
  fields: PromptField[];
  submit: string;
  danger?: boolean;
  note?: string;
  onSubmit: (values: Record<string, string>) => Promise<void>;
}

/** Une una página nueva de valores con lo ya cargado (hashes, conjuntos, listas, ordenados y streams se leen por páginas). */
export function mergeValue(prev: KvValue, next: KvValue): KvValue {
  if (prev.type === "hash" && next.type === "hash") return { ...next, fields: [...prev.fields, ...next.fields] };
  if (prev.type === "set" && next.type === "set") return { ...next, members: [...prev.members, ...next.members] };
  if (prev.type === "list" && next.type === "list") return { ...next, start: prev.start, items: [...prev.items, ...next.items] };
  if (prev.type === "zset" && next.type === "zset") return { ...next, start: prev.start, members: [...prev.members, ...next.members] };
  if (prev.type === "stream" && next.type === "stream") return { ...next, entries: [...prev.entries, ...next.entries] };
  return next;
}

/** ¿Hay más por leer? Y desde qué posición. */
export function nextPosition(value: KvValue): string | null {
  switch (value.type) {
    case "hash":
    case "set":
      return value.cursor !== "0" ? value.cursor : null;
    case "list":
      return value.start + value.items.length < value.total ? String(value.start + value.items.length) : null;
    case "zset":
      return value.start + value.members.length < value.total ? String(value.start + value.members.length) : null;
    case "stream":
      return value.nextBefore;
    default:
      return null;
  }
}

/** Visor y editor de una clave de Redis, con el contenido propio de su tipo. */
export default function RedisKeyTab(props: Props) {
  const { profileId, db, keyName, readOnly } = props;
  const [info, setInfo] = useState<KvKeyInfo | null>(null);
  const [value, setValue] = useState<KvValue | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [gone, setGone] = useState(false);
  const [loading, setLoading] = useState(false);
  const [dialog, setDialog] = useState<Dialog | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [i, v] = await Promise.all([api.kvKeyInfo(profileId, db, keyName), api.kvValue(profileId, db, keyName, "0", PAGE)]);
      setInfo(i);
      setValue(v);
      setGone(false);
    } catch (e) {
      const text = errorText(e);
      if (/ya no existe|no longer exists/i.test(text)) {
        setGone(true);
        setValue(null);
        setInfo(null);
      } else setError(text);
    } finally {
      setLoading(false);
    }
  }, [profileId, db, keyName]);

  useEffect(() => {
    void load();
  }, [load]);

  const more = async () => {
    if (!value) return;
    const position = nextPosition(value);
    if (position === null) return;
    try {
      const next = await api.kvValue(profileId, db, keyName, position, PAGE);
      setValue((prev) => (prev ? mergeValue(prev, next) : next));
    } catch (e) {
      setError(errorText(e));
    }
  };

  /** Aplica un cambio y vuelve a leer la clave; el error del servidor se muestra tal cual. */
  const apply = async (mutation: KvMutation) => {
    await api.kvApply(profileId, db, keyName, mutation);
    await load();
  };

  const guarded = (mutation: KvMutation) => () => {
    setError(null);
    apply(mutation).catch((e) => setError(errorText(e)));
  };

  const canWrite = !readOnly;
  const writeTitle = readOnly ? t("Habilita la escritura para hacer cambios") : undefined;

  const ask = (d: Dialog) => setDialog(d);

  // --- Diálogos de edición -------------------------------------------------------------------------

  const editTtl = () =>
    ask({
      title: t("Caducidad"),
      fields: [
        {
          name: "seconds",
          label: t("Segundos hasta que caduque"),
          value: info?.ttlMs != null ? String(Math.ceil(info.ttlMs / 1000)) : "",
          hint: t("Vacío = sin caducidad."),
        },
      ],
      submit: t("Guardar"),
      onSubmit: (v) => apply({ op: "setTtl", seconds: parseSeconds(v.seconds) }),
    });

  const remove = () =>
    ask({
      title: t("Eliminar la clave"),
      note: t("Se eliminará {key} con todo su contenido. No se puede deshacer.", { key: keyName }),
      fields: props.production ? [{ name: "confirm", label: t("Escribe el nombre de la clave para confirmar") }] : [],
      submit: t("Eliminar"),
      danger: true,
      onSubmit: async (v) => {
        if (props.production && v.confirm !== keyName) throw new Error(t("El nombre no coincide."));
        await api.kvApply(profileId, db, keyName, { op: "delete" });
        props.onDeleted?.();
      },
    });

  const editString = (current: string) =>
    ask({
      title: t("Editar el texto"),
      fields: [
        { name: "value", label: t("Valor"), value: current, multiline: true },
        { name: "keep", label: t("Conservar la caducidad"), type: "checkbox", value: "true" },
      ],
      submit: t("Guardar"),
      onSubmit: (v) => apply({ op: "setString", value: v.value, keepTtl: v.keep === "true" }),
    });

  const hashField = (field: string, current: string) =>
    ask({
      title: field ? t("Editar el campo") : t("Añadir un campo"),
      fields: [
        { name: "field", label: t("Campo"), value: field },
        { name: "value", label: t("Valor"), value: current, multiline: true },
      ],
      submit: t("Guardar"),
      onSubmit: (v) => apply({ op: "hashSet", field: v.field, value: v.value }),
    });

  const listItem = (index: number, current: string) =>
    ask({
      title: t("Editar el elemento {n}", { n: index }),
      fields: [{ name: "value", label: t("Valor"), value: current, multiline: true }],
      submit: t("Guardar"),
      onSubmit: (v) => apply({ op: "listSet", index, value: v.value }),
    });

  const push = (front: boolean) =>
    ask({
      title: front ? t("Añadir al principio") : t("Añadir al final"),
      fields: [{ name: "value", label: t("Valor"), multiline: true }],
      submit: t("Añadir"),
      onSubmit: (v) => apply({ op: "listPush", value: v.value, front }),
    });

  const addMember = () =>
    ask({
      title: t("Añadir un miembro"),
      fields: [{ name: "member", label: t("Miembro") }],
      submit: t("Añadir"),
      onSubmit: (v) => apply({ op: "setAdd", member: v.member }),
    });

  const zsetMember = (member: string, score: number | null) =>
    ask({
      title: member ? t("Editar la puntuación") : t("Añadir un miembro"),
      fields: [
        { name: "member", label: t("Miembro"), value: member },
        { name: "score", label: t("Puntuación"), value: score === null ? "" : String(score) },
      ],
      submit: t("Guardar"),
      onSubmit: async (v) => {
        const score = Number(v.score);
        if (v.score.trim() === "" || !Number.isFinite(score)) throw new Error(t("La puntuación debe ser un número."));
        await apply({ op: "zsetAdd", member: v.member, score });
      },
    });

  const addEntry = () =>
    ask({
      title: t("Añadir una entrada"),
      note: t("Un campo por línea, con el formato campo=valor. El id lo asigna Redis."),
      fields: [{ name: "fields", label: t("Campos"), multiline: true, placeholder: "tipo=login\nusuario=ana" }],
      submit: t("Añadir"),
      onSubmit: (v) => apply({ op: "streamAdd", fields: parseFieldLines(v.fields) }),
    });

  // --- Cuerpo por tipo -----------------------------------------------------------------------------

  const iconButton = (title: string, icon: "edit" | "trash" | "plus", onClick: () => void, danger = false) => (
    <button className={"ghost icon-btn" + (danger ? " danger-hover" : "")} title={canWrite ? title : writeTitle} aria-label={title} disabled={!canWrite} onClick={onClick}>
      <Icon name={icon} size={13} />
    </button>
  );

  const body = (): ReactNode => {
    if (!value) return null;
    switch (value.type) {
      case "string":
        return (
          <div className="kv-string">
            {value.binary ? (
              <>
                <div className="alert alert-warn">
                  <Icon name="alert" size={15} />
                  <span>{t("El valor no es texto (son {n} bytes). Se muestra el principio en hexadecimal y no se puede editar.", { n: value.bytes })}</span>
                </div>
                <pre className="kv-text">{value.hex}</pre>
              </>
            ) : (
              <>
                {value.truncated && (
                  <div className="alert alert-warn">
                    <Icon name="alert" size={15} />
                    <span>{t("El valor es muy grande ({size}): se muestra solo el principio y no se puede editar aquí.", { size: formatBytes(value.bytes) ?? "" })}</span>
                  </div>
                )}
                <pre className="kv-text">{value.text}</pre>
              </>
            )}
            <div>
              <button
                disabled={!canWrite || value.binary || value.truncated}
                title={canWrite ? undefined : writeTitle}
                onClick={() => editString(value.text)}
              >
                <Icon name="edit" size={13} /> {t("Editar el texto")}
              </button>
            </div>
          </div>
        );
      case "hash":
        return (
          <KvTable
            head={[t("Campo"), t("Valor")]}
            rows={value.fields.map((f) => ({
              key: f.field,
              cells: [f.field, f.value],
              actions: (
                <>
                  {iconButton(t("Editar el campo"), "edit", () => hashField(f.field, f.value))}
                  {iconButton(t("Eliminar el campo"), "trash", guarded({ op: "hashDelete", field: f.field }), true)}
                </>
              ),
            }))}
            footer={
              <button disabled={!canWrite} title={writeTitle} onClick={() => hashField("", "")}>
                <Icon name="plus" size={13} /> {t("Añadir un campo")}
              </button>
            }
          />
        );
      case "list":
        return (
          <KvTable
            head={["#", t("Valor")]}
            rows={value.items.map((item, i) => ({
              key: String(value.start + i),
              cells: [String(value.start + i), item],
              actions: (
                <>
                  {iconButton(t("Editar el elemento"), "edit", () => listItem(value.start + i, item))}
                  {iconButton(t("Quitar el elemento"), "trash", guarded({ op: "listRemove", value: item }), true)}
                </>
              ),
            }))}
            footer={
              <>
                <button disabled={!canWrite} title={writeTitle} onClick={() => push(true)}>
                  <Icon name="plus" size={13} /> {t("Añadir al principio")}
                </button>
                <button disabled={!canWrite} title={writeTitle} onClick={() => push(false)}>
                  <Icon name="plus" size={13} /> {t("Añadir al final")}
                </button>
              </>
            }
          />
        );
      case "set":
        return (
          <KvTable
            head={[t("Miembro")]}
            rows={value.members.map((m) => ({
              key: m,
              cells: [m],
              actions: iconButton(t("Quitar el miembro"), "trash", guarded({ op: "setRemove", member: m }), true),
            }))}
            footer={
              <button disabled={!canWrite} title={writeTitle} onClick={addMember}>
                <Icon name="plus" size={13} /> {t("Añadir un miembro")}
              </button>
            }
          />
        );
      case "zset":
        return (
          <KvTable
            head={[t("Miembro"), t("Puntuación")]}
            rows={value.members.map((m) => ({
              key: m.member,
              cells: [m.member, String(m.score)],
              actions: (
                <>
                  {iconButton(t("Editar la puntuación"), "edit", () => zsetMember(m.member, m.score))}
                  {iconButton(t("Quitar el miembro"), "trash", guarded({ op: "zsetRemove", member: m.member }), true)}
                </>
              ),
            }))}
            footer={
              <button disabled={!canWrite} title={writeTitle} onClick={() => zsetMember("", null)}>
                <Icon name="plus" size={13} /> {t("Añadir un miembro")}
              </button>
            }
          />
        );
      case "stream":
        return (
          <div className="kv-stream">
            {value.entries.map((entry) => (
              <div key={entry.id} className="kv-entry">
                <div className="kv-entry-head">
                  <code>{entry.id}</code>
                  {iconButton(t("Eliminar la entrada"), "trash", guarded({ op: "streamDelete", id: entry.id }), true)}
                </div>
                <dl>
                  {entry.fields.map((f, i) => (
                    <div key={i}>
                      <dt>{f.field}</dt>
                      <dd>{f.value}</dd>
                    </div>
                  ))}
                </dl>
              </div>
            ))}
            <div>
              <button disabled={!canWrite} title={writeTitle} onClick={addEntry}>
                <Icon name="plus" size={13} /> {t("Añadir una entrada")}
              </button>
            </div>
          </div>
        );
      default:
        return (
          <div className="alert alert-warn">
            <Icon name="alert" size={15} />
            <span>{t("Hyrax todavía no muestra las claves de tipo {kind}. Usa la consola para consultarla.", { kind: value.kind })}</span>
          </div>
        );
    }
  };

  const hasMore = value ? nextPosition(value) !== null : false;
  const shown = value
    ? value.type === "hash"
      ? value.fields.length
      : value.type === "set"
        ? value.members.length
        : value.type === "list"
          ? value.items.length
          : value.type === "zset"
            ? value.members.length
            : value.type === "stream"
              ? value.entries.length
              : null
    : null;

  return (
    <div className={"tab-body" + (props.production ? " is-prod" : "")}>
      <div className="toolbar wrap">
        <span className="chip chip-plain kv-key" title={keyName}>
          <Icon name="key" size={13} />
          <code>{keyName}</code>
        </span>
        {info && <span className={"chip chip-plain kv-kind kv-kind-" + info.kind}>{info.kind}</span>}
        <span className="chip chip-plain">db{db}</span>
        <ModeChip
          readOnly={readOnly}
          production={props.production}
          database={props.serverLabel}
          target="server"
          onSet={props.onSetReadOnly}
          onError={setError}
        />
        <span className="spacer" />
        <button onClick={() => void copyText(keyName)} title={t("Copiar nombre")}>
          <Icon name="copy" size={13} /> {t("Copiar nombre")}
        </button>
        <button onClick={() => void load()} disabled={loading}>
          <Icon name="refresh" size={13} /> {t("Actualizar")}
        </button>
        <button onClick={editTtl} disabled={!canWrite || gone} title={canWrite ? undefined : writeTitle}>
          {t("Caducidad…")}
        </button>
        <button className="danger" onClick={remove} disabled={!canWrite || gone} title={canWrite ? undefined : writeTitle}>
          <Icon name="trash" size={13} /> {t("Eliminar")}
        </button>
      </div>
      {info && (
        <div className="kv-info">
          <span>{formatTtl(info.ttlMs)}</span>
          {info.length !== null && (
            <span>
              {info.kind === "string" ? t("{n} bytes", { n: info.length }) : t("{n} elementos", { n: info.length })}
              {shown !== null && shown < info.length ? " · " + t("se muestran {n}", { n: shown }) : ""}
            </span>
          )}
          {formatBytes(info.memory) && <span>{t("Memoria: {size}", { size: formatBytes(info.memory) ?? "" })}</span>}
          {info.encoding && <span>{t("Codificación: {name}", { name: info.encoding })}</span>}
        </div>
      )}
      {error && (
        <div className="alert alert-error">
          <Icon name="alert" size={15} />
          <span>{error}</span>
        </div>
      )}
      {gone && (
        <div className="alert alert-warn">
          <Icon name="alert" size={15} />
          <span>{t("La clave ya no existe (se eliminó o caducó).")}</span>
        </div>
      )}
      <div className="kv-body">{body()}</div>
      {hasMore && (
        <div className="kv-more">
          <button onClick={() => void more()}>{t("Cargar más")}</button>
        </div>
      )}
      {dialog && <KvPrompt {...dialog} onClose={() => setDialog(null)} />}
    </div>
  );
}

interface TableRow {
  key: string;
  cells: string[];
  actions?: ReactNode;
}

function KvTable({ head, rows, footer }: { head: string[]; rows: TableRow[]; footer?: ReactNode }) {
  return (
    <div className="kv-table-wrap">
      <table className="kv-table">
        <thead>
          <tr>
            {head.map((h) => (
              <th key={h}>{h}</th>
            ))}
            <th />
          </tr>
        </thead>
        <tbody>
          {rows.map((row) => (
            <tr key={row.key}>
              {row.cells.map((cell, i) => (
                <td key={i}>
                  <code>{cell}</code>
                </td>
              ))}
              <td className="kv-actions">{row.actions}</td>
            </tr>
          ))}
          {rows.length === 0 && (
            <tr>
              <td colSpan={head.length + 1} className="muted">
                {t("Sin elementos")}
              </td>
            </tr>
          )}
        </tbody>
      </table>
      {footer && <div className="kv-footer">{footer}</div>}
    </div>
  );
}

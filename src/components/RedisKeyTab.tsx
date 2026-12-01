import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { api, errorText, type KvKey, type KvKeyInfo, type KvMutation, type KvValue } from "../api";
import { copyText } from "../clipboard";
import KvTable from "./KvTable";
import { RedisExportDialog } from "./RedisTransferDialogs";
import { escapeGlob } from "../redisTree";
import RedisStreamGroups from "./RedisStreamGroups";
import { bitCount, bitLines, formatBytes, formatJsonForSave, formatTtl, hexLines, isCompactJson, parseFieldLines, parseJsonContainer, parseSeconds, prettyJson } from "../kv";
import Icon from "./Icon";
import KvPrompt, { type PromptField } from "./KvPrompt";
import ModeChip from "./ModeChip";
import { t } from "../i18n";

interface Props {
  profileId: string;
  db: number;
  keyName: string;
  /** Los bytes del nombre en hexadecimal cuando no es UTF-8: así se abre la clave exacta. */
  keyHex?: string | null;
  production: boolean;
  /** Lo que hay que escribir para confirmar en producción (`host:puerto`). */
  serverLabel: string;
  /** La conexión está en solo lectura (la escritura se habilita por 10 minutos). */
  readOnly: boolean;
  onSetReadOnly: (readOnly: boolean, confirm?: string) => Promise<void>;
  /** La clave se eliminó desde este visor. */
  onDeleted?: () => void;
  /** La clave se renombró: la pestaña debe pasar a la nueva. */
  onRenamed?: (newKey: string) => void;
  /** Abrir otra clave (la copia que se acaba de hacer). */
  onOpenKey?: (key: string) => void;
  /** Cambió el conjunto de claves (se eliminó, renombró o duplicó una): el árbol debe volver a leerse. */
  onChanged?: () => void;
}

const PAGE = 100;
/** Hasta cuántos bytes trae el visor en hexadecimal: si el valor es más largo, no se puede editar como bytes. */
const HEX_EDIT_LIMIT = 4096;

type StringMode = "text" | "json" | "hex" | "bits";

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
  const ref = useMemo<KvKey>(() => (props.keyHex ? { hex: props.keyHex } : keyName), [keyName, props.keyHex]);
  const [info, setInfo] = useState<KvKeyInfo | null>(null);
  const [value, setValue] = useState<KvValue | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [gone, setGone] = useState(false);
  const [loading, setLoading] = useState(false);
  const [dialog, setDialog] = useState<Dialog | null>(null);
  const [mode, setMode] = useState<StringMode | null>(null);
  const [exporting, setExporting] = useState(false);
  /** Coordenadas de los miembros mostrados de un conjunto ordenado, si se pidieron (`null` = no se pidieron). */
  const [geo, setGeo] = useState<Record<string, { lon: number; lat: number } | null> | null>(null);

  /** Cada cuántos segundos se vuelve a leer la clave (0 = no). Vuelve a la primera página del valor. */
  const [auto, setAuto] = useState(0);
  /** Cuándo se leyó la información (para que la cuenta atrás de la caducidad avance sin pedir nada). */
  const fetchedAt = useRef(Date.now());
  const [now, setNow] = useState(Date.now());

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [i, v] = await Promise.all([api.kvKeyInfo(profileId, db, ref), api.kvValue(profileId, db, ref, "0", PAGE)]);
      fetchedAt.current = Date.now();
      setGeo(null);
      setNow(fetchedAt.current);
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
  }, [profileId, db, ref]);

  useEffect(() => {
    void load();
  }, [load]);

  // Cuenta atrás de la caducidad: se repinta cada segundo; al llegar a cero se vuelve a leer (la clave ya no estará).
  const ttlLeft = info?.ttlMs != null ? Math.max(0, info.ttlMs - (now - fetchedAt.current)) : null;
  const hasTtl = info?.ttlMs != null;
  useEffect(() => {
    if (!hasTtl) return;
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [hasTtl, info]);
  const expired = hasTtl && ttlLeft === 0;
  useEffect(() => {
    if (!expired) return;
    const timer = setTimeout(() => void load(), 600);
    return () => clearTimeout(timer);
  }, [expired, load]);

  // Actualización automática: no pisa un diálogo abierto ni una lectura en curso, y se detiene con la pestaña oculta.
  const busyRef = useRef(false);
  busyRef.current = loading || dialog !== null;
  useEffect(() => {
    if (!auto) return;
    const timer = setInterval(() => {
      if (!busyRef.current && !document.hidden) void load();
    }, auto * 1000);
    return () => clearInterval(timer);
  }, [auto, load]);

  const more = async () => {
    if (!value) return;
    const position = nextPosition(value);
    if (position === null) return;
    try {
      const next = await api.kvValue(profileId, db, ref, position, PAGE);
      setValue((prev) => (prev ? mergeValue(prev, next) : next));
    } catch (e) {
      setError(errorText(e));
    }
  };

  /** Aplica un cambio y vuelve a leer la clave; el error del servidor se muestra tal cual. */
  const apply = async (mutation: KvMutation) => {
    await api.kvApply(profileId, db, ref, mutation);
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
        await api.kvApply(profileId, db, ref, { op: "delete" });
        props.onChanged?.();
        props.onDeleted?.();
      },
    });

  const rename = () =>
    ask({
      title: t("Renombrar la clave"),
      fields: [
        { name: "to", label: t("Nombre nuevo"), value: keyName },
        { name: "overwrite", label: t("Reemplazar si ya existe una clave con ese nombre"), type: "checkbox", value: "false" },
      ],
      submit: t("Renombrar"),
      onSubmit: async (v) => {
        const done = await api.kvApply(profileId, db, ref, { op: "rename", to: v.to, overwrite: v.overwrite === "true" });
        props.onChanged?.();
        props.onRenamed?.(done.id ?? v.to);
      },
    });

  const duplicate = () =>
    ask({
      title: t("Duplicar la clave"),
      note: t("La copia conserva el contenido y la caducidad."),
      fields: [
        { name: "to", label: t("Nombre de la copia"), value: keyName + ":copia" },
        { name: "overwrite", label: t("Reemplazar si ya existe una clave con ese nombre"), type: "checkbox", value: "false" },
      ],
      submit: t("Duplicar"),
      onSubmit: async (v) => {
        const done = await api.kvApply(profileId, db, ref, { op: "copy", to: v.to, overwrite: v.overwrite === "true" });
        props.onChanged?.();
        props.onOpenKey?.(done.id ?? v.to);
      },
    });

  /** `wasCompact`: en JSON, el formato en que estaba guardado, que es el que se propone al guardar. */
  const editString = (current: string, asJson: boolean, wasCompact = false) =>
    ask({
      title: asJson ? t("Editar el JSON") : t("Editar el texto"),
      fields: [
        { name: "value", label: t("Valor"), value: current, multiline: true },
        ...(asJson
          ? [{ name: "compact", label: t("Guardar en una sola línea"), type: "checkbox" as const, value: String(wasCompact) }]
          : []),
        { name: "keep", label: t("Conservar la caducidad"), type: "checkbox", value: "true" },
      ],
      submit: t("Guardar"),
      onSubmit: (v) => {
        const text = asJson ? formatJsonForSave(v.value, v.compact === "true") : v.value;
        return apply({ op: "setString", value: text, keepTtl: v.keep === "true" });
      },
    });

  /** Reemplaza el documento RedisJSON entero; el JSON se comprueba aquí y otra vez en el backend. */
  const editJson = (current: string) =>
    ask({
      title: t("Editar el JSON"),
      note: t("Reemplaza el documento entero. Puede ser cualquier valor JSON."),
      fields: [{ name: "json", label: t("Documento"), value: current, multiline: true }],
      submit: t("Guardar"),
      onSubmit: (v) => {
        let parsed: unknown;
        try {
          parsed = JSON.parse(v.json);
        } catch (e) {
          throw new Error(t("El JSON no es válido: {error}", { error: e instanceof Error ? e.message : String(e) }));
        }
        return apply({ op: "jsonSet", json: JSON.stringify(parsed) });
      },
    });

  const addSample = () =>
    ask({
      title: t("Añadir una muestra"),
      note: t("Sin marca de tiempo se usa la hora del servidor."),
      fields: [
        { name: "value", label: t("Valor") },
        { name: "timestamp", label: t("Marca de tiempo (ms desde 1970, opcional)") },
      ],
      submit: t("Añadir"),
      onSubmit: (v) => {
        const value = Number(v.value);
        if (v.value.trim() === "" || !Number.isFinite(value)) throw new Error(t("El valor debe ser un número."));
        const stamp = v.timestamp.trim() === "" ? null : Number(v.timestamp);
        if (stamp !== null && (!Number.isInteger(stamp) || stamp < 0)) throw new Error(t("La marca de tiempo debe ser un entero positivo."));
        return apply({ op: "tsAdd", timestamp: stamp, value });
      },
    });

  const editHex = (hex: string) =>
    ask({
      title: t("Editar los bytes"),
      note: t("Bytes en hexadecimal, con o sin espacios (por ejemplo DE AD BE EF)."),
      fields: [
        { name: "hex", label: t("Bytes"), value: hex, multiline: true },
        { name: "keep", label: t("Conservar la caducidad"), type: "checkbox", value: "true" },
      ],
      submit: t("Guardar"),
      onSubmit: (v) => apply({ op: "setBytes", hex: v.hex, keepTtl: v.keep === "true" }),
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

  const stringBody = (v: Extract<KvValue, { type: "string" }>): ReactNode => {
    const json = v.binary || v.truncated ? null : parseJsonContainer(v.text);
    const modes: StringMode[] = [...(v.binary ? [] : (["text"] as StringMode[])), ...(json ? (["json"] as StringMode[]) : []), "hex", "bits"];
    const current: StringMode = mode && modes.includes(mode) ? mode : modes[0];
    const hexComplete = v.bytes <= HEX_EDIT_LIMIT;
    const label: Record<StringMode, string> = { text: t("Texto"), json: "JSON", hex: "Hex", bits: t("Bits") };
    return (
      <div className="kv-string">
        {modes.length > 1 && (
          <div className="segmented kv-modes" role="group" aria-label={t("Cómo ver el valor")}>
            {modes.map((m) => (
              <button key={m} className={m === current ? "active" : ""} aria-pressed={m === current} onClick={() => setMode(m)}>
                {label[m]}
              </button>
            ))}
          </div>
        )}
        {v.hyperloglog != null && (
          <div className="alert alert-info" role="note">
            <Icon name="database" size={15} />
            <span>{t("HyperLogLog: unos {n} elementos distintos (estimación, con un error de alrededor del 0,81 %). Se puede ampliar con PFADD desde la consola.", { n: v.hyperloglog.toLocaleString() })}</span>
          </div>
        )}
        {v.binary && v.hyperloglog == null && (
          <div className="alert alert-warn">
            <Icon name="alert" size={15} />
            <span>{t("El valor no es texto ({n} bytes): se muestra en hexadecimal.", { n: v.bytes })}</span>
          </div>
        )}
        {v.truncated && !v.binary && (
          <div className="alert alert-warn">
            <Icon name="alert" size={15} />
            <span>{t("El valor es muy grande ({size}): se muestra solo el principio y no se puede editar aquí.", { size: formatBytes(v.bytes) ?? "" })}</span>
          </div>
        )}
        {current === "text" && <pre className="kv-text">{v.text}</pre>}
        {current === "json" && json !== null && <pre className="kv-text">{prettyJson(json)}</pre>}
        {current === "bits" && (
          <>
            <p className="muted">
              {t("Bit 0 = el más significativo del primer byte (como GETBIT y SETBIT). Bits a 1 en lo mostrado: {n}.", { n: bitCount(v.hex ?? "") })}
              {!hexComplete ? " " + t("Se muestran los primeros {n} bytes.", { n: HEX_EDIT_LIMIT }) : ""}
            </p>
            <pre className="kv-text kv-hex" aria-label={t("Bits del valor")}>{bitLines(v.hex ?? "")}</pre>
          </>
        )}
        {current === "hex" && (
          <>
            {!hexComplete && <p className="muted">{t("Se muestran los primeros {n} bytes.", { n: HEX_EDIT_LIMIT })}</p>}
            <pre className="kv-text kv-hex">{hexLines(v.hex ?? "")}</pre>
          </>
        )}
        <div className="kv-edit-row">
          {current === "bits" ? null : current === "hex" ? (
            <button disabled={!canWrite || !hexComplete} title={canWrite ? (hexComplete ? undefined : t("Es demasiado grande para editarlo como bytes.")) : writeTitle} onClick={() => editHex(v.hex ?? "")}>
              <Icon name="edit" size={13} /> {t("Editar los bytes")}
            </button>
          ) : (
            <button
              disabled={!canWrite || v.binary || v.truncated}
              title={canWrite ? undefined : writeTitle}
              onClick={() => editString(current === "json" && json !== null ? prettyJson(json) : v.text, current === "json", isCompactJson(v.text))}
            >
              <Icon name="edit" size={13} /> {current === "json" ? t("Editar el JSON") : t("Editar el texto")}
            </button>
          )}
        </div>
      </div>
    );
  };

  /** Pide las coordenadas de los miembros mostrados (GEOPOS): sirve si el conjunto ordenado es de geolocalización. */
  const showCoordinates = async (members: string[]) => {
    setError(null);
    try {
      const points = await api.kvGeoPositions(profileId, db, ref, members);
      setGeo(Object.fromEntries(members.map((m, i) => [m, points[i] ?? null])));
    } catch (e) {
      setError(errorText(e));
    }
  };

  const body = (): ReactNode => {
    if (!value) return null;
    switch (value.type) {
      case "string":
        return stringBody(value);
      case "json": {
        let shown = value.text;
        if (!value.truncated) {
          try {
            shown = JSON.stringify(JSON.parse(value.text), null, 2);
          } catch {
            // se muestra tal cual
          }
        }
        return (
          <div className="kv-string">
            <div className="alert alert-info" role="note">
              <Icon name="database" size={15} />
              <span>{t("Documento RedisJSON ({root}, {size}).", { root: value.root || "—", size: formatBytes(value.bytes) ?? "" })}</span>
            </div>
            {value.truncated && (
              <div className="alert alert-warn">
                <Icon name="alert" size={15} />
                <span>{t("El documento es muy grande: se muestra solo el principio y no se puede editar aquí.")}</span>
              </div>
            )}
            <pre className="kv-text" aria-label={t("Documento JSON")}>{shown}</pre>
            <div className="kv-edit-row">
              <button disabled={!canWrite || value.truncated} title={canWrite ? undefined : writeTitle} onClick={() => editJson(shown)}>
                <Icon name="edit" size={13} /> {t("Editar el JSON")}
              </button>
            </div>
          </div>
        );
      }
      case "timeSeries":
        return (
          <div className="kv-string">
            <KvTable head={[t("Campo"), t("Valor")]} rows={value.info.map((p) => ({ key: p.field, cells: [p.field, p.value] }))} />
            <h3>{t("Muestras más recientes ({n} de {total})", { n: value.samples.length, total: value.total })}</h3>
            <KvTable
              head={[t("Fecha"), t("Marca de tiempo"), t("Valor")]}
              rows={value.samples.map((s) => ({ key: String(s.ts), cells: [new Date(s.ts).toLocaleString(), String(s.ts), String(s.value)] }))}
              footer={
                <button disabled={!canWrite} title={writeTitle} onClick={addSample}>
                  <Icon name="plus" size={13} /> {t("Añadir una muestra")}
                </button>
              }
            />
          </div>
        );
      case "probabilistic":
        return (
          <div className="kv-string">
            <div className="alert alert-info" role="note">
              <Icon name="database" size={15} />
              <span>{t("Estructura probabilística: {name}. Se consulta y se modifica desde la consola (por ejemplo con BF.ADD o TOPK.ADD).", { name: value.name })}</span>
            </div>
            <KvTable head={[t("Campo"), t("Valor")]} rows={value.info.map((p) => ({ key: p.field, cells: [p.field, p.value] }))} />
            {value.top.length > 0 && (
              <>
                <h3>{t("Los más frecuentes")}</h3>
                <KvTable head={[t("Elemento"), t("Recuento")]} rows={value.top.map((p) => ({ key: p.field, cells: [p.field, p.value] }))} />
              </>
            )}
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
          <>
          <KvTable
            head={geo ? [t("Miembro"), t("Puntuación"), t("Longitud"), t("Latitud")] : [t("Miembro"), t("Puntuación")]}
            rows={value.members.map((m) => ({
              key: m.member,
              cells: geo ? [m.member, String(m.score), geo[m.member] ? geo[m.member]!.lon.toFixed(5) : "—", geo[m.member] ? geo[m.member]!.lat.toFixed(5) : "—"] : [m.member, String(m.score)],
              actions: (
                <>
                  {iconButton(t("Editar la puntuación"), "edit", () => zsetMember(m.member, m.score))}
                  {iconButton(t("Quitar el miembro"), "trash", guarded({ op: "zsetRemove", member: m.member }), true)}
                </>
              ),
            }))}
            footer={
              <>
                <button disabled={!canWrite} title={writeTitle} onClick={() => zsetMember("", null)}>
                  <Icon name="plus" size={13} /> {t("Añadir un miembro")}
                </button>
                <button title={t("Si el conjunto es de geolocalización (GEOADD), muestra la longitud y la latitud de cada miembro")} onClick={() => (geo ? setGeo(null) : void showCoordinates(value.members.map((m) => m.member)))}>
                  {geo ? t("Ocultar coordenadas") : t("Ver coordenadas")}
                </button>
              </>
            }
          />
          {geo && Object.values(geo).every((p) => p === null) && (
            <div className="alert alert-warn">
              <Icon name="alert" size={15} />
              <span>{t("Ningún miembro tiene coordenadas: este conjunto ordenado no parece de geolocalización.")}</span>
            </div>
          )}
          </>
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
            <RedisStreamGroups profileId={profileId} db={db} keyRef={ref} canWrite={canWrite} writeTitle={writeTitle} />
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
        <select aria-label={t("Actualizar solo")} value={auto} onChange={(e) => setAuto(Number(e.target.value))} title={t("Vuelve a leer la clave cada cierto tiempo")}>
          <option value={0}>{t("Manual")}</option>
          <option value={5}>{t("Cada 5 s")}</option>
          <option value={15}>{t("Cada 15 s")}</option>
          <option value={60}>{t("Cada 60 s")}</option>
        </select>
        <button onClick={() => setExporting(true)} disabled={gone || !!props.keyHex} title={props.keyHex ? t("El nombre no es texto: usa el menú de la base para exportar") : t("Exportar esta clave como JSON")}>
          <Icon name="download" size={13} /> {t("Exportar")}
        </button>
        <button onClick={rename} disabled={!canWrite || gone} title={canWrite ? undefined : writeTitle}>
          {t("Renombrar…")}
        </button>
        <button onClick={duplicate} disabled={!canWrite || gone} title={canWrite ? undefined : writeTitle}>
          {t("Duplicar…")}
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
          <span>{formatTtl(ttlLeft)}</span>
          {info.length !== null && (
            <span>
              {info.kind === "string" ? t("{n} bytes", { n: info.length }) : t("{n} elementos", { n: info.length })}
              {shown !== null && shown < info.length ? " · " + t("se muestran {n}", { n: shown }) : ""}
            </span>
          )}
          {formatBytes(info.memory) && <span>{t("Memoria: {size}", { size: formatBytes(info.memory) ?? "" })}</span>}
          {info.encoding && <span>{t("Codificación: {name}", { name: info.encoding })}</span>}
          {info.hex && <span title={info.hex}>{t("El nombre no es texto: se abre por sus bytes.")}</span>}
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
      {exporting && <RedisExportDialog profileId={profileId} db={db} pattern={escapeGlob(keyName)} kind={null} onClose={() => setExporting(false)} />}
    </div>
  );
}

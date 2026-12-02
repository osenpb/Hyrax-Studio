import { useCallback, useEffect, useRef, useState } from "react";
import { api, errorText, KV_KINDS, type KvKeyItem, type KvKind } from "../api";
import { formatDuration } from "../kv";
import { t } from "../i18n";
import Icon from "./Icon";

interface Props {
  profileId: string;
  db: number;
  /** Patrón con el que se abre (el de la carpeta pulsada, o vacío para toda la base). */
  initialPattern: string;
  production: boolean;
  /** Cambia cuando el conjunto de claves cambió desde fuera: se vuelve a leer. */
  refreshN?: number;
  onOpenKey: (key: string, hex: string | null) => void;
}

const PAGE = 200;
const WANTED = 100;
const MAX_ROUNDS = 20;

/** Las claves de una base (o de una carpeta) en la pantalla principal, sin tener que bajar por el árbol. Solo lee. */
export default function RedisKeysTab({ profileId, db, initialPattern, production, refreshN, onOpenKey }: Props) {
  const [typed, setTyped] = useState(initialPattern);
  const [filter, setFilter] = useState<{ pattern: string; kind: KvKind | "" }>({ pattern: initialPattern, kind: "" });
  const [keys, setKeys] = useState<KvKeyItem[]>([]);
  const [cursor, setCursor] = useState("0");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  /** Una respuesta de un filtro anterior no pisa la del actual. */
  const generation = useRef(0);

  const load = useCallback(
    async (from: string, previous: KvKeyItem[]) => {
      const mine = ++generation.current;
      setLoading(true);
      setError(null);
      let next = from;
      let found = previous;
      const seen = new Set(found.map((k) => k.hex ?? k.key));
      try {
        // Un `SCAN` con filtro puede devolver páginas vacías: se insiste hasta reunir unas cuantas.
        for (let round = 0; round < MAX_ROUNDS; round++) {
          const page = await api.kvScan(profileId, db, next, filter.pattern, PAGE, filter.kind || null);
          if (mine !== generation.current) return;
          const fresh = page.keys.filter((k) => !seen.has(k.hex ?? k.key));
          fresh.forEach((k) => seen.add(k.hex ?? k.key));
          found = [...found, ...fresh];
          next = page.cursor;
          if (next === "0" || found.length - previous.length >= WANTED) break;
        }
      } catch (e) {
        if (mine !== generation.current) return;
        setError(errorText(e));
      }
      setKeys(found);
      setCursor(next);
      setLoading(false);
    },
    [profileId, db, filter],
  );

  useEffect(() => {
    setKeys([]);
    void load("0", []);
    return () => {
      generation.current++;
    };
  }, [load, refreshN]);

  const sorted = [...keys].sort((a, b) => a.key.localeCompare(b.key));

  return (
    <div className={"tab-body" + (production ? " is-prod" : "")}>
      <form
        className="toolbar wrap"
        onSubmit={(e) => {
          e.preventDefault();
          setFilter((f) => ({ ...f, pattern: typed }));
        }}
      >
        <span className="chip chip-plain">
          <Icon name="database" size={13} /> db{db}
        </span>
        {production && <span className="chip chip-prod">{t("PRODUCCIÓN")}</span>}
        <input
          className="kv-keys-pattern"
          aria-label={t("Buscar claves por patrón")}
          placeholder={t("Patrón (user:*)")}
          value={typed}
          spellCheck={false}
          onChange={(e) => setTyped(e.target.value)}
        />
        <select aria-label={t("Tipo de las claves listadas")} value={filter.kind} onChange={(e) => setFilter({ pattern: typed, kind: e.target.value as KvKind | "" })}>
          <option value="">{t("Todos los tipos")}</option>
          {KV_KINDS.map((k) => (
            <option key={k} value={k}>
              {k}
            </option>
          ))}
        </select>
        <button type="submit">
          <Icon name="search" size={12} /> {t("Buscar")}
        </button>
        <span className="spacer" />
        <button type="button" onClick={() => void load("0", [])} disabled={loading}>
          <Icon name="refresh" size={12} /> {t("Actualizar")}
        </button>
      </form>

      {error && (
        <div className="alert alert-error">
          <Icon name="alert" size={15} />
          <span>{error}</span>
        </div>
      )}

      <div className="kv-keys">
        {sorted.length > 0 && (
          <table className="grid struct-table">
            <thead>
              <tr>
                <th>{t("Tipo")}</th>
                <th>{t("Clave")}</th>
                <th>{t("Expira en")}</th>
              </tr>
            </thead>
            <tbody>
              {sorted.map((k) => (
                <tr key={k.hex ?? k.key} onClick={() => onOpenKey(k.key, k.hex)}>
                  <td>
                    <span className={"kv-kind kv-kind-" + k.kind}>{k.kind}</span>
                  </td>
                  <td>
                    <button type="button" className="kv-keys-open" title={t("Abrir clave")}>
                      {k.key}
                    </button>
                  </td>
                  <td className={k.ttlMs === null ? "null" : ""}>{k.ttlMs === null ? "—" : formatDuration(k.ttlMs)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
        {!loading && !error && sorted.length === 0 && (
          <div className="grid-empty">{cursor !== "0" ? t("Todavía no hay coincidencias; se puede seguir buscando.") : filter.pattern || filter.kind ? t("Ninguna clave coincide") : t("Sin claves")}</div>
        )}
      </div>

      <div className="statusbar">
        <span className="muted">{loading ? t("Cargando…") : t("{n} claves cargadas", { n: keys.length })}</span>
        <span className="spacer" />
        {!loading && cursor !== "0" && (
          <button type="button" className="small" onClick={() => void load(cursor, keys)}>
            {t("Cargar más claves…")}
          </button>
        )}
      </div>
    </div>
  );
}

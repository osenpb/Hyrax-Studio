import { useCallback, useEffect, useMemo, useState } from "react";
import { api, errorText, type ResultSet } from "../api";
import Icon from "./Icon";
import ResultGrid from "./ResultGrid";
import { t } from "../i18n";

interface Props {
  connId: string;
  /** Base de datos de la sesión: en producción hay que escribirla para cancelar o terminar una sesión. */
  database: string;
  production: boolean;
}

interface ViewDef {
  key: string;
  label: string;
  hint: string;
  /** Columna con el pid sobre el que se puede actuar. */
  pid?: string;
  /** Se refresca sola cada pocos segundos. */
  live?: boolean;
}

const VIEWS: ViewDef[] = [
  { key: "sessions", label: "Sesiones", hint: "Conexiones del servidor y lo que están ejecutando (pg_stat_activity).", pid: "pid", live: true },
  { key: "blocking", label: "Bloqueos", hint: "Quién espera a quién: sesión bloqueada y la que la bloquea.", pid: "blocking_pid", live: true },
  { key: "locks", label: "Locks", hint: "Locks de la base actual, concedidos y en espera (pg_locks).", pid: "pid", live: true },
  { key: "tables", label: "Tablas", hint: "Tamaños, filas vivas y muertas (dead_pct estima el espacio sin recuperar), recorridos y último vacuum." },
  { key: "indexes", label: "Índices", hint: "Tamaño y uso de cada índice. «unused» marca los que nunca se han usado y no son únicos ni clave primaria." },
  { key: "databases", label: "Bases", hint: "Tamaño, conexiones y aciertos de caché por base de datos." },
  { key: "roles", label: "Roles", hint: "Roles del servidor con sus atributos y de qué roles son miembros." },
  { key: "privileges", label: "Privilegios", hint: "Permisos explícitos sobre tablas, vistas y secuencias. Un objeto sin filas solo es accesible para su dueño." },
  { key: "extensions", label: "Extensiones", hint: "Extensiones instaladas y si hay una versión más nueva disponible." },
  { key: "available", label: "Disponibles", hint: "Extensiones que el servidor ofrece y todavía no están instaladas." },
];

const REFRESH_MS = 5000;

export default function OpsTab({ connId, database, production }: Props) {
  const [view, setView] = useState(VIEWS[0]);
  const [result, setResult] = useState<ResultSet | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [filter, setFilter] = useState("");
  const [auto, setAuto] = useState(false);
  const [updated, setUpdated] = useState<Date | null>(null);
  const [pending, setPending] = useState<{ pid: number; terminate: boolean } | null>(null);
  const [confirm, setConfirm] = useState("");
  const [acting, setActing] = useState(false);
  const [note, setNote] = useState<string | null>(null);

  const load = useCallback(
    async (quiet = false) => {
      if (!quiet) setLoading(true);
      try {
        setResult(await api.opsView(connId, view.key));
        setError(null);
        setUpdated(new Date());
      } catch (e) {
        setError(errorText(e));
      } finally {
        setLoading(false);
      }
    },
    [connId, view.key],
  );

  useEffect(() => {
    setResult(null);
    setPending(null);
    setNote(null);
    void load();
  }, [load]);

  useEffect(() => {
    if (!auto || !view.live) return;
    const timer = setInterval(() => void load(true), REFRESH_MS);
    return () => clearInterval(timer);
  }, [auto, view.live, load]);

  const shown: ResultSet | null = useMemo(() => {
    if (!result) return null;
    const needle = filter.trim().toLowerCase();
    if (!needle) return result;
    const rows = result.rows.filter((r) => r.some((c) => c !== null && c.toLowerCase().includes(needle)));
    return { ...result, rows, totalRows: rows.length, truncated: false };
  }, [result, filter]);

  const pidIndex = shown && view.pid ? shown.columns.indexOf(view.pid) : -1;

  const act = async () => {
    if (!pending) return;
    setActing(true);
    try {
      await api.opsSignal(connId, pending.pid, pending.terminate, confirm);
      setNote(
        pending.terminate
          ? t("Sesión {pid} terminada.", { pid: pending.pid })
          : t("Se pidió cancelar la consulta de la sesión {pid}.", { pid: pending.pid }),
      );
      setPending(null);
      setConfirm("");
      await load(true);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setActing(false);
    }
  };

  const ask = (pid: number, terminate: boolean) => {
    setPending({ pid, terminate });
    setConfirm("");
    setError(null);
    setNote(null);
  };

  return (
    <div className={"tab-body" + (production ? " is-prod" : "")}>
      <div className="toolbar wrap">
        <div className="segmented" role="group" aria-label={t("Vista")}>
          {VIEWS.map((v) => (
            <button key={v.key} className={v.key === view.key ? "active" : ""} onClick={() => setView(v)} title={t(v.hint)}>
              {t(v.label)}
            </button>
          ))}
        </div>
        <span className="spacer" />
        {view.live && (
          <label className="ops-auto" title={t("Refresca cada {n} segundos", { n: REFRESH_MS / 1000 })}>
            <input type="checkbox" checked={auto} onChange={(e) => setAuto(e.target.checked)} /> {t("Auto")}
          </label>
        )}
        <button onClick={() => void load()} disabled={loading}>
          <Icon name="refresh" size={13} /> {t("Refrescar")}
        </button>
      </div>

      <div className="ops-bar">
        <input
          className="ops-filter"
          aria-label={t("Filtrar filas")}
          placeholder={t("Filtrar filas…")}
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
        />
        <span className="muted">{t(view.hint)}</span>
      </div>

      {error && (
        <div className="alert alert-error">
          <Icon name="alert" size={15} />
          <span>{error}</span>
        </div>
      )}
      {note && (
        <div className="alert alert-ok">
          <Icon name="alert" size={15} />
          <span>{note}</span>
        </div>
      )}
      {pending && (
        <div className="alert alert-warn ops-confirm">
          <Icon name="alert" size={15} />
          <span>
            {pending.terminate
              ? t("Terminar la sesión {pid} cierra su conexión y deshace su transacción abierta.", { pid: pending.pid })
              : t("Cancelar la consulta de la sesión {pid} (la conexión sigue abierta).", { pid: pending.pid })}
          </span>
          {production && (
            <input
              aria-label={t("Confirmación")}
              placeholder={t("Escribe «{name}» para confirmar", { name: database })}
              value={confirm}
              onChange={(e) => setConfirm(e.target.value)}
            />
          )}
          <button className={pending.terminate ? "danger" : "primary"} disabled={acting || (production && confirm !== database)} onClick={() => void act()}>
            {pending.terminate ? t("Terminar sesión") : t("Cancelar consulta")}
          </button>
          <button className="ghost" onClick={() => setPending(null)}>
            {t("Cancelar")}
          </button>
        </div>
      )}

      <div className="ops-body">
        <div className="grid-host">
          {shown && shown.rows.length === 0 && !loading ? (
            <div className="empty-hint">
              <p>{filter ? t("Ninguna fila coincide con el filtro.") : t("Sin filas.")}</p>
            </div>
          ) : (
            shown && (
              <ResultGrid
                result={shown}
                selectionActions={(rows) => {
                  if (rows.length !== 1 || pidIndex < 0) return null;
                  const pid = Number(shown.rows[rows[0]]?.[pidIndex]);
                  if (!Number.isInteger(pid)) return null;
                  return (
                    <>
                      <button className="small" onClick={() => ask(pid, false)}>
                        <Icon name="stop" size={12} /> {t("Cancelar consulta")}
                      </button>
                      <button className="small danger" onClick={() => ask(pid, true)}>
                        <Icon name="power" size={12} /> {t("Terminar sesión")}
                      </button>
                    </>
                  );
                }}
              />
            )
          )}
          {loading && !shown && <div className="loading">{t("Cargando…")}</div>}
        </div>
      </div>

      <div className="statusbar">
        {shown && (
          <span className="muted">
            {shown.totalRows === 1 ? t("1 fila") : t("{n} filas", { n: shown.totalRows.toLocaleString() })}
            {result?.truncated && " · " + t("se muestran las primeras filas")}
          </span>
        )}
        <span className="spacer" />
        {updated && <span className="muted">{t("Actualizado {time}", { time: updated.toLocaleTimeString() })}</span>}
      </div>
    </div>
  );
}

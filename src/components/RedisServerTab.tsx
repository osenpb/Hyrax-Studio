import { useCallback, useEffect, useRef, useState } from "react";
import { api, errorText, type KvAnalysis, type KvClientInfo, type KvSearchIndex, type KvServerSummary, type KvSlowEntry } from "../api";
import { formatBytes, formatDuration } from "../kv";
import Icon from "./Icon";
import KvTable from "./KvTable";
import ModeChip from "./ModeChip";
import { t } from "../i18n";

interface Props {
  profileId: string;
  /** Base que se analiza al empezar. */
  db: number;
  production: boolean;
  serverLabel: string;
  readOnly: boolean;
  onSetReadOnly: (readOnly: boolean, confirm?: string) => Promise<void>;
  onOpenKey: (db: number, key: string, hex?: string | null) => void;
}

type Section = "summary" | "clients" | "slowlog" | "keys" | "search";

const SAMPLES = [1000, 2500, 5000];

const percent = (used: number, max: number) => (max > 0 ? Math.min(100, Math.round((used * 100) / max)) : null);

/** Panel de un servidor de Redis: resumen, clientes, consultas lentas y análisis de claves. */
export default function RedisServerTab({ profileId, db: initialDb, production, serverLabel, readOnly, onSetReadOnly, onOpenKey }: Props) {
  const [section, setSection] = useState<Section>("summary");
  const [error, setError] = useState<string | null>(null);
  const [summary, setSummary] = useState<KvServerSummary | null>(null);
  const [clients, setClients] = useState<KvClientInfo[] | null>(null);
  const [slow, setSlow] = useState<KvSlowEntry[] | null>(null);
  const [analysis, setAnalysis] = useState<KvAnalysis | null>(null);
  const [analysisDb, setAnalysisDb] = useState(initialDb);
  const [sample, setSample] = useState(SAMPLES[0]);
  const [indexes, setIndexes] = useState<KvSearchIndex[] | null>(null);
  const [searchIndex, setSearchIndex] = useState("");
  const [searchQuery, setSearchQuery] = useState("");
  const [searchOut, setSearchOut] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [auto, setAuto] = useState(false);
  const busyRef = useRef(false);
  busyRef.current = busy;

  const load = useCallback(
    async (which: Section) => {
      setBusy(true);
      setError(null);
      try {
        if (which === "summary") setSummary(await api.kvServerSummary(profileId));
        else if (which === "clients") setClients(await api.kvClients(profileId));
        else if (which === "slowlog") setSlow(await api.kvSlowlog(profileId, 64));
        else if (which === "search") setIndexes(await api.kvSearchIndexes(profileId));
      } catch (e) {
        setError(errorText(e));
      } finally {
        setBusy(false);
      }
    },
    [profileId],
  );

  useEffect(() => {
    if (section !== "keys") void load(section);
  }, [section, load]);

  // Actualización automática del resumen y de los clientes (no del análisis, que cuesta más).
  useEffect(() => {
    if (!auto || section === "keys" || section === "slowlog") return;
    const timer = setInterval(() => {
      if (!busyRef.current && !document.hidden) void load(section);
    }, 5000);
    return () => clearInterval(timer);
  }, [auto, section, load]);

  const analyze = async () => {
    setBusy(true);
    setError(null);
    try {
      setAnalysis(await api.kvAnalyzeKeys(profileId, analysisDb, sample));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const runSearch = async () => {
    setBusy(true);
    setError(null);
    try {
      setSearchOut(await api.kvSearch(profileId, analysisDb, searchIndex, searchQuery, 20));
    } catch (e) {
      setSearchOut(null);
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const kill = async (client: KvClientInfo) => {
    setError(null);
    try {
      await api.kvKillClient(profileId, client.id);
      await load("clients");
    } catch (e) {
      setError(errorText(e));
    }
  };

  const tab = (id: Section, label: string) => (
    <button key={id} className={section === id ? "active" : ""} aria-pressed={section === id} onClick={() => setSection(id)}>
      {label}
    </button>
  );

  const memoryPercent = summary ? percent(summary.usedMemory, summary.maxMemory) : null;

  return (
    <div className={"tab-body" + (production ? " is-prod" : "")}>
      <div className="toolbar wrap">
        <span className="chip chip-plain">
          <Icon name="server" size={13} /> {serverLabel}
        </span>
        <ModeChip readOnly={readOnly} production={production} database={serverLabel} target="server" onSet={onSetReadOnly} onError={setError} />
        <span className="spacer" />
        {(section === "summary" || section === "clients") && (
          <label className="inline-select kv-nowrap">
            <input type="checkbox" checked={auto} onChange={(e) => setAuto(e.target.checked)} /> {t("Actualizar cada 5 s")}
          </label>
        )}
        {section !== "keys" && section !== "search" && (
          <button onClick={() => void load(section)} disabled={busy}>
            <Icon name="refresh" size={13} /> {t("Actualizar")}
          </button>
        )}
      </div>
      <div className="segmented kv-sections" role="group" aria-label={t("Secciones del servidor")}>
        {tab("summary", t("Resumen"))}
        {tab("clients", t("Clientes"))}
        {tab("slowlog", t("Consultas lentas"))}
        {tab("keys", t("Claves"))}
        {tab("search", t("Búsqueda"))}
      </div>
      {error && (
        <div className="alert alert-error">
          <Icon name="alert" size={15} />
          <span>{error}</span>
        </div>
      )}

      {section === "summary" && summary && (
        <div className="kv-server">
          <dl className="kv-facts">
            <div>
              <dt>{t("Servidor")}</dt>
              <dd>{summary.version}</dd>
            </div>
            <div>
              <dt>{t("Modo y rol")}</dt>
              <dd>
                {summary.mode || "—"} · {summary.role || "—"}
                {summary.connectedReplicas > 0 ? ` · ${t("{n} réplicas", { n: summary.connectedReplicas })}` : ""}
              </dd>
            </div>
            <div>
              <dt>{t("Encendido desde hace")}</dt>
              <dd>{formatDuration(summary.uptimeSeconds * 1000)}</dd>
            </div>
            <div>
              <dt>{t("Clientes")}</dt>
              <dd>
                {summary.connectedClients}
                {summary.blockedClients > 0 ? ` · ${t("{n} bloqueados", { n: summary.blockedClients })}` : ""}
              </dd>
            </div>
            <div>
              <dt>{t("Memoria")}</dt>
              <dd>
                {formatBytes(summary.usedMemory)} · {t("pico")} {formatBytes(summary.usedMemoryPeak)}
                {summary.maxMemory > 0 ? ` · ${t("tope")} ${formatBytes(summary.maxMemory)} (${memoryPercent}%)` : ` · ${t("sin tope")}`}
                {summary.maxMemoryPolicy && summary.maxMemory > 0 ? ` · ${summary.maxMemoryPolicy}` : ""}
              </dd>
            </div>
            <div>
              <dt>{t("Operaciones por segundo")}</dt>
              <dd>
                {summary.opsPerSec} · {t("{n} en total", { n: summary.totalCommands.toLocaleString() })}
              </dd>
            </div>
            <div>
              <dt>{t("Aciertos de caché")}</dt>
              <dd>
                {summary.hitRate === null ? t("sin lecturas todavía") : `${summary.hitRate.toFixed(1)}%`} ({summary.keyspaceHits.toLocaleString()} / {summary.keyspaceMisses.toLocaleString()})
              </dd>
            </div>
            <div>
              <dt>{t("Claves caducadas y expulsadas")}</dt>
              <dd>
                {summary.expiredKeys.toLocaleString()} · {summary.evictedKeys.toLocaleString()}
              </dd>
            </div>
            <div>
              <dt>{t("Persistencia")}</dt>
              <dd>{summary.persistence || t("ninguna")}</dd>
            </div>
            <div>
              <dt>{t("Sistema")}</dt>
              <dd>{summary.os || "—"}</dd>
            </div>
          </dl>
          {memoryPercent !== null && (
            <div className="kv-meter" role="meter" aria-label={t("Memoria usada")} aria-valuemin={0} aria-valuemax={100} aria-valuenow={memoryPercent}>
              <span style={{ width: memoryPercent + "%" }} />
            </div>
          )}
          <h3>{t("Claves por base")}</h3>
          {summary.databases.length === 0 ? (
            <p className="muted">{t("Ninguna base tiene claves.")}</p>
          ) : (
            <KvTable
              head={[t("Base"), t("Claves")]}
              rows={summary.databases.map(([index, keys]) => ({
                key: String(index),
                cells: ["db" + index, keys.toLocaleString()],
                actions: (
                  <button
                    className="ghost"
                    onClick={() => {
                      setAnalysisDb(index);
                      setSection("keys");
                    }}
                  >
                    {t("Analizar claves")}
                  </button>
                ),
              }))}
            />
          )}
        </div>
      )}

      {section === "clients" && clients && (
        <KvTable
          head={[t("Id"), t("Dirección"), t("Nombre"), t("Usuario"), t("Base"), t("Conectado"), t("Inactivo"), t("Última orden")]}
          rows={clients.map((c) => ({
            key: String(c.id),
            cells: [String(c.id) + (c.isSelf ? " (Hyrax)" : ""), c.addr, c.name || "—", c.user || "—", "db" + c.db, formatDuration(c.ageSeconds * 1000), formatDuration(c.idleSeconds * 1000), c.lastCommand || "—"],
            actions: (
              <button
                className="ghost icon-btn danger-hover"
                disabled={readOnly || c.isSelf || production}
                title={c.isSelf ? t("Es esta aplicación") : production ? t("No disponible en producción") : readOnly ? t("Habilita la escritura para hacer cambios") : t("Cerrar la conexión de este cliente")}
                aria-label={t("Cerrar el cliente {id}", { id: c.id })}
                onClick={() => void kill(c)}
              >
                <Icon name="power" size={13} />
              </button>
            ),
          }))}
        />
      )}

      {section === "slowlog" && slow && (
        <>
          <p className="muted">{t("Las órdenes que más tardaron según el servidor (SLOWLOG). Los argumentos largos se cortan.")}</p>
          <KvTable
            head={[t("Cuándo"), t("Duración"), t("Orden"), t("Cliente")]}
            rows={slow.map((s) => ({
              key: String(s.id),
              cells: [new Date(s.at * 1000).toLocaleString(), `${(s.micros / 1000).toFixed(s.micros >= 10000 ? 0 : 1)} ms`, s.command, s.client || "—"],
            }))}
          />
        </>
      )}

      {section === "search" && (
        <div className="kv-analysis">
          <p className="muted">{t("Índices de RediSearch (módulo de Redis Stack). La consulta se envía como argumento y la búsqueda solo lee.")}</p>
          {indexes && indexes.length === 0 && <p className="muted">{t("No hay índices de búsqueda.")}</p>}
          {indexes && indexes.length > 0 && (
            <KvTable
              head={[t("Índice"), t("Documentos"), t("Sobre"), t("Prefijos"), t("Campos")]}
              rows={indexes.map((i) => ({
                key: i.name,
                cells: [i.name, i.docs.toLocaleString(), i.on || "—", i.prefixes.join(", ") || "—", i.attributes.join(", ") || "—"],
                actions: (
                  <button className="ghost" onClick={() => setSearchIndex(i.name)}>
                    {t("Buscar")}
                  </button>
                ),
              }))}
            />
          )}
          <form
            className="toolbar wrap"
            onSubmit={(e) => {
              e.preventDefault();
              if (!busy && searchIndex && searchQuery.trim()) void runSearch();
            }}
          >
            <label className="inline-select">
              {t("Índice")}
              <input aria-label={t("Índice de búsqueda")} value={searchIndex} spellCheck={false} onChange={(e) => setSearchIndex(e.target.value)} />
            </label>
            <label className="inline-select grow">
              {t("Consulta")}
              <input aria-label={t("Consulta de búsqueda")} value={searchQuery} placeholder="@title:hola" spellCheck={false} onChange={(e) => setSearchQuery(e.target.value)} />
            </label>
            <button type="submit" className="primary" disabled={busy || !searchIndex || !searchQuery.trim()}>
              <Icon name="search" size={12} /> {t("Buscar")}
            </button>
          </form>
          {searchOut !== null && <pre className="kv-text" aria-label={t("Resultado de la búsqueda")}>{searchOut}</pre>}
        </div>
      )}

      {section === "keys" && (
        <div className="kv-analysis">
          <div className="toolbar wrap">
            <label className="inline-select">
              {t("Base")}
              <input type="number" min={0} className="kv-db-input" aria-label={t("Base que se analiza")} value={analysisDb} onChange={(e) => setAnalysisDb(Math.max(0, Math.floor(Number(e.target.value)) || 0))} />
            </label>
            <label className="inline-select">
              {t("Muestra")}
              <select aria-label={t("Tamaño de la muestra")} value={sample} onChange={(e) => setSample(Number(e.target.value))}>
                {SAMPLES.map((n) => (
                  <option key={n} value={n}>
                    {t("{n} claves", { n: n.toLocaleString() })}
                  </option>
                ))}
              </select>
            </label>
            <button className="primary" onClick={() => void analyze()} disabled={busy}>
              <Icon name="play" size={12} /> {t("Analizar")}
            </button>
          </div>
          <p className="muted">{t("Es un muestreo (SCAN y MEMORY USAGE): no recorre bases enormes enteras ni bloquea el servidor.")}</p>
          {analysis && (
            <>
              <p>
                {t("Se midieron {n} claves", { n: analysis.sampled.toLocaleString() })} · {formatBytes(analysis.totalBytes)} · {t("{n} sin caducidad", { n: analysis.withoutTtl.toLocaleString() })}
                {analysis.partial ? ` · ${t("la muestra es parcial: hay más claves")}` : ` · ${t("se recorrió toda la base")}`}
              </p>
              <h3>{t("Por tipo")}</h3>
              <KvTable head={[t("Tipo"), t("Claves"), t("Memoria")]} rows={analysis.byKind.map((k) => ({ key: k.kind, cells: [k.kind, k.keys.toLocaleString(), formatBytes(k.bytes) ?? "—"] }))} />
              <h3>{t("Las más grandes")}</h3>
              <KvTable
                head={[t("Clave"), t("Tipo"), t("Memoria"), t("Caducidad")]}
                rows={analysis.biggest.map((k) => ({
                  key: k.hex ?? k.key,
                  cells: [k.key, k.kind, formatBytes(k.bytes) ?? "—", k.ttlMs === null ? t("Sin caducidad") : formatDuration(k.ttlMs)],
                  actions: (
                    <button className="ghost" onClick={() => onOpenKey(analysisDb, k.key, k.hex)}>
                      {t("Abrir")}
                    </button>
                  ),
                }))}
              />
            </>
          )}
        </div>
      )}
    </div>
  );
}

import { useState } from "react";
import { api, errorText, MAX_SSH_JUMPS, noMongo, noSsh, type AiWriteAccess, type ConnectionProfile, type Engine, type SshSettings } from "../api";
import { detectEngine, parseConnectionString, parseMongoUri, parseRedisUri } from "../connstring";
import { CATEGORIES, categoryOf, engineCan, enginesOf, engineSpec, type EngineCategory } from "../engines";
import { t } from "../i18n";
import EngineLogo from "./EngineLogo";
import Icon from "./Icon";
import SshHopFields from "./SshHopFields";

interface Props {
  initial: ConnectionProfile | null;
  /** Motor preseleccionado al crear una conexión nueva (por omisión PostgreSQL). */
  initialEngine?: Engine;
  onSave: (profile: ConnectionProfile) => Promise<void>;
  onClose: () => void;
}

/** El SSH guardado, sin ningún secreto en memoria (los guardados se quedan en el almacén del sistema). */
function loadedSsh(ssh: SshSettings | undefined): SshSettings {
  const base = ssh ?? noSsh();
  return { ...base, secret: "", jumps: (base.jumps ?? []).map((j) => ({ ...loadedSsh(j), jumps: [] })) };
}

function blank(engine: Engine = "postgres"): ConnectionProfile {
  const spec = engineSpec(engine);
  return {
    id: crypto.randomUUID(),
    name: "",
    host: "localhost",
    port: spec.defaultPort,
    database: spec.defaultDatabase,
    user: spec.defaultUser,
    password: "",
    sslMode: "disable",
    readOnly: true,
    production: false,
    caCertPath: null,
    hasPassword: false,
    ssh: noSsh(),
    engine,
    mongo: noMongo(),
    sqlite: { path: "" },
    redis: { db: 0 },
  };
}

/** Nombre del archivo de una ruta de Windows o de Unix. */
const baseName = (path: string) => path.trim().split(/[\\/]/).pop() ?? "";

/** El aviso de permisos excesivos de una conexión de producción. */
function WriteAccessNotice({ checking, result, disabled, onCheck }: { checking: boolean; result: { found: AiWriteAccess | null } | null; disabled: boolean; onCheck: () => void }) {
  if (checking) return <div className="muted">{t("Comprobando los permisos del usuario…")}</div>;
  const found = result?.found;
  if (found) {
    if (!found.superuser && found.writableTables === 0 && found.creatableSchemas === 0) {
      return <div className="alert alert-ok">{t("El usuario no puede escribir en esta base: es lo recomendable en producción.")}</div>;
    }
    return (
      <div className="alert alert-error" role="alert">
        <Icon name="alert" size={15} />
        <span>
          {found.superuser
            ? t("Permisos excesivos: el usuario es superusuario. En producción conviene una cuenta de solo lectura.")
            : t("Permisos excesivos: el usuario puede escribir (tablas con escritura: {tables}; schemas donde puede crear: {schemas}). En producción conviene una cuenta de solo lectura.", {
                tables: found.writableTables,
                schemas: found.creatableSchemas,
              })}
        </span>
      </div>
    );
  }
  return (
    <div className="write-access">
      <span className="muted">{result ? t("No se pudieron comprobar los permisos del usuario de la base.") : t("Sin comprobar si el usuario de la base puede escribir.")}</span>
      <button type="button" className="small" disabled={disabled} onClick={onCheck}>
        {t("Comprobar permisos")}
      </button>
    </div>
  );
}

export default function ConnectionDialog({ initial, initialEngine, onSave, onClose }: Props) {
  const [p, setP] = useState<ConnectionProfile>(
    initial
      ? {
          ...initial,
          password: "",
          ssh: loadedSsh(initial.ssh),
          engine: initial.engine ?? "postgres",
          mongo: initial.mongo ?? noMongo(),
          sqlite: initial.sqlite ?? { path: "" },
          redis: initial.redis ?? { db: 0 },
        }
      : blank(initialEngine),
  );
  // Huella vista y aún sin confiar: `hop` es el índice del salto (0 = primero) o null para el servidor final.
  const [unknownKey, setUnknownKey] = useState<{ hop: number | null; fp: string } | null>(null);
  const [message, setMessage] = useState<{ ok: boolean; text: string } | null>(null);
  const [busy, setBusy] = useState(false);

  const set = <K extends keyof ConnectionProfile>(key: K, value: ConnectionProfile[K]) =>
    setP((prev) => ({ ...prev, [key]: value }));

  const mongo = p.engine === "mongodb";
  const fileBased = !!engineSpec(p.engine).fileBased;
  const redis = p.engine === "redis";

  const chooseEngine = (engine: Engine) => {
    if (initial || engine === p.engine) return;
    setMessage(null);
    setUnknownKey(null);
    const spec = engineSpec(engine);
    setP((prev) => ({
      ...prev,
      engine,
      port: spec.defaultPort,
      database: spec.defaultDatabase,
      user: spec.defaultUser,
      sslMode: "disable",
      ssh: engineCan(engine, "ssh_tunnel") ? prev.ssh : noSsh(),
      mongo: noMongo(),
      sqlite: { path: "" },
      redis: { db: 0 },
    }));
  };

  const category = categoryOf(p.engine);
  const chooseCategory = (next: EngineCategory) => {
    if (next !== category) chooseEngine(enginesOf(next)[0].id);
  };
  const sshAllowed = engineCan(p.engine, "ssh_tunnel");

  const [raw, setRaw] = useState("");
  const applyString = (text: string) => {
    setRaw("");
    if (!text.trim()) return;
    try {
      const engine = detectEngine(text);
      if (engine && initial && engine !== p.engine) {
        throw new Error(t("Esta conexión es de {engine}; la cadena es de otro motor.", { engine: engineSpec(p.engine).label }));
      }
      const done = (hasPassword: boolean, notes: string[]) =>
        setMessage({
          ok: true,
          text: [t("Cadena aplicada.") + (hasPassword ? " " + t("La contraseña se guardará en el almacén del sistema.") : ""), ...notes].join(" "),
        });
      if (engine === "mongodb") {
        const { fields, mongo: settings, notes } = parseMongoUri(text);
        setP((prev) => ({
          ...prev,
          ...fields,
          engine: "mongodb",
          mongo: settings,
          ssh: noSsh(),
          database: fields.database ?? "",
          user: fields.user ?? "",
          port: fields.port ?? prev.port,
        }));
        done(!!fields.password, notes);
      } else if (engine === "redis") {
        const { fields, db, notes } = parseRedisUri(text);
        setP((prev) => ({ ...prev, ...fields, engine: "redis", ssh: engineCan("redis", "ssh_tunnel") ? prev.ssh : noSsh(), database: "", redis: { db: db ?? 0 } }));
        done(!!fields.password, notes);
      } else {
        const { fields, notes } = parseConnectionString(text);
        setP((prev) => ({ ...prev, ...fields, engine: "postgres" }));
        done(!!fields.password, notes);
      }
    } catch (e) {
      setMessage({ ok: false, text: errorText(e) });
    }
  };

  const portOk = (n: number) => Number.isInteger(n) && n >= 1 && n <= 65535;
  const dbOk = Number.isInteger(p.redis.db) && p.redis.db >= 0 && p.redis.db < 1000;
  const valid = fileBased
    ? !!p.sqlite.path.trim()
    : redis
    ? !!p.host.trim() && portOk(p.port) && dbOk
    : mongo
    ? !!p.host.trim() && portOk(p.port)
    : p.host.trim() &&
      p.database.trim() &&
      p.user.trim() &&
      portOk(p.port) &&
      (!p.ssh.enabled || [p.ssh, ...p.ssh.jumps].every((h) => h.host.trim() && h.user.trim() && portOk(h.port)));
  // Para guardar hace falta haber confiado en la huella de cada servidor SSH, saltos incluidos (se obtienen con «Probar»).
  const canSave = valid && (!sshAllowed || !p.ssh.enabled || [p.ssh, ...p.ssh.jumps].every((h) => !!h.fingerprint));
  const finalName =
    p.name.trim() ||
    (fileBased
      ? baseName(p.sqlite.path)
      : redis
      ? `${p.user ? p.user + "@" : ""}${p.host}:${p.port}/${p.redis.db}`
      : mongo ? `${p.user ? p.user + "@" : ""}${p.host}` : `${p.user}@${p.host}/${p.database}`);
  const setSqlite = (path: string) => {
    setMessage(null);
    setP((prev) => ({ ...prev, sqlite: { ...prev.sqlite, path } }));
  };

  const chooseFile = async () => {
    try {
      const picked = await api.pickSqliteFile();
      if (picked) setSqlite(picked);
    } catch (e) {
      setMessage({ ok: false, text: errorText(e) });
    }
  };

  const setMongo = <K extends keyof ConnectionProfile["mongo"]>(key: K, value: ConnectionProfile["mongo"][K]) =>
    setP((prev) => {
      const next = { ...prev, mongo: { ...prev.mongo, [key]: value } };
      return next;
    });

  /** Aplica un cambio a un servidor SSH: el final (`index` null) o un salto. */
  const updateHop = <K extends keyof SshSettings>(index: number | null, key: K, value: SshSettings[K]) => {
    const changesServer = key === "host" || key === "port";
    if (changesServer) setUnknownKey(null);
    const apply = (prev: SshSettings): SshSettings => {
      const hop = { ...prev, [key]: value };
      // Otro servidor SSH no puede heredar la huella de confianza del anterior.
      if (changesServer) hop.fingerprint = null;
      // Pasar de clave a contraseña (o al revés) cambia el significado del secreto guardado.
      if (key === "keyPath" && (prev.keyPath === null) !== (value === null) && !hop.secret) hop.clearSecret = true;
      if (key === "secret" && value) hop.clearSecret = false;
      // Con agente no hay clave ni contraseña propias: se sueltan (el backend también las descarta).
      if (key === "useAgent" && value) {
        hop.keyPath = null;
        hop.secret = "";
        const saved = index === null ? initial?.ssh : initial?.ssh?.jumps?.[index];
        if (saved?.hasSecret) hop.clearSecret = true;
      }
      if (key === "useAgent" && !value) hop.agentIdentity = null;
      return hop;
    };
    setP((prev) => {
      if (index === null) return { ...prev, ssh: { ...apply(prev.ssh), jumps: prev.ssh.jumps } };
      return { ...prev, ssh: { ...prev.ssh, jumps: prev.ssh.jumps.map((j, i) => (i === index ? apply(j) : j)) } };
    });
  };
  const setSsh = <K extends keyof SshSettings>(key: K, value: SshSettings[K]) => updateHop(null, key, value);

  const addJump = () => {
    setUnknownKey(null);
    setP((prev) =>
      prev.ssh.jumps.length >= MAX_SSH_JUMPS ? prev : { ...prev, ssh: { ...prev.ssh, jumps: [...prev.ssh.jumps, noSsh()] } },
    );
  };
  const removeJump = (index: number) => {
    setUnknownKey(null);
    // Los secretos guardados de los saltos siguientes cambian de posición: se piden de nuevo en vez de arrastrarlos.
    setP((prev) => ({
      ...prev,
      ssh: {
        ...prev.ssh,
        jumps: prev.ssh.jumps
          .filter((_, i) => i !== index)
          .map((j, i) => (i >= index ? { ...j, hasSecret: false, secret: "", clearSecret: false } : j)),
      },
    }));
  };

  // El backend responde HYRAX_SSH_UNKNOWN_KEY:<huella> o HYRAX_SSH_CHANGED_KEY:<huella>, con «@<salto>» al final
  // (0 = primer salto) cuando el servidor es un salto y sin sufijo cuando es el servidor final.
  const explainError = (text: string) => {
    const hopOf = (n: string | undefined) => (n === undefined ? null : Number(n));
    const unknown = text.match(/HYRAX_SSH_UNKNOWN_KEY:(SHA256:[^\s@]+)(?:@(\d+))?/);
    if (unknown) {
      setUnknownKey({ hop: hopOf(unknown[2]), fp: unknown[1] });
      return t("El servidor SSH se presenta por primera vez. Comprueba que esta huella es la de tu servidor y confía en ella para continuar.");
    }
    const changed = text.match(/HYRAX_SSH_CHANGED_KEY:(SHA256:[^\s@]+)(?:@(\d+))?/);
    if (changed) {
      const hop = hopOf(changed[2]);
      const expected = hop === null ? p.ssh.fingerprint : p.ssh.jumps[hop]?.fingerprint;
      const where = hop === null ? "" : t("Salto SSH {n}: ", { n: hop + 1 });
      return where + t("¡La clave del servidor SSH cambió! Esperada: {expected}. Recibida: {received}. Puede ser un ataque de intermediario; si el cambio es legítimo, pulsa «Olvidar» y vuelve a confiar.", { expected: String(expected), received: changed[1] });
    }
    return text;
  };

  // Al marcar una conexión de PostgreSQL como producción se mira si su usuario podría escribir. El resultado solo vale
  // para los datos de conexión con los que se obtuvo.
  const accessKey = (q: ConnectionProfile) => JSON.stringify([q.host, q.port, q.database, q.user, q.password, q.sslMode, q.caCertPath, q.ssh]);
  const [access, setAccess] = useState<{ key: string; found: AiWriteAccess | null } | null>(null);
  const [checking, setChecking] = useState(false);
  const checkAccess = async (q: ConnectionProfile) => {
    const key = accessKey(q);
    setChecking(true);
    try {
      setAccess({ key, found: await api.connectionWriteAccess(q) });
    } catch {
      setAccess({ key, found: null });
    } finally {
      setChecking(false);
    }
  };
  const checksAccess = p.production && p.engine === "postgres";
  const current = checksAccess && access?.key === accessKey(p) ? access : null;
  const markProduction = (on: boolean) => {
    set("production", on);
    if (on && p.engine === "postgres" && valid) void checkAccess({ ...p, production: true });
  };

  const test = async () => {
    setBusy(true);
    setMessage(null);
    try {
      const version = await api.testConnection(p);
      setMessage({ ok: true, text: version });
      if (checksAccess) await checkAccess(p);
    } catch (e) {
      setMessage({ ok: false, text: explainError(errorText(e)) });
    } finally {
      setBusy(false);
    }
  };

  const save = async () => {
    setBusy(true);
    try {
      await onSave({ ...p, name: finalName });
    } catch (e) {
      setMessage({ ok: false, text: errorText(e) });
      setBusy(false);
    }
  };

  const sshBlock = (
    <>
      <label className="check">
        <input type="checkbox" checked={p.ssh.enabled} onChange={(e) => setSsh("enabled", e.target.checked)} />
        <span>
          <strong>{t("Conectar por un túnel SSH")}</strong>
          <small>{t("El servidor de arriba se alcanza desde el servidor SSH (útil si Postgres no es accesible directamente).")}</small>
        </span>
      </label>
      {p.ssh.enabled && (
        <>
          {p.ssh.jumps.map((jump, i) => (
            <fieldset key={i} className="ssh-jump">
              <legend>
                {t("Salto SSH {n}", { n: i + 1 })}
                <button type="button" className="small" onClick={() => removeJump(i)}>
                  {t("Quitar")}
                </button>
              </legend>
              <SshHopFields
                hop={jump}
                saved={initial?.ssh?.jumps?.[i]}
                suffix={` (${t("salto {n}", { n: i + 1 })})`}
                unknownKey={unknownKey?.hop === i ? unknownKey.fp : null}
                onChange={(key, value) => updateHop(i, key, value)}
              />
            </fieldset>
          ))}
          {p.ssh.jumps.length < MAX_SSH_JUMPS && (
            <div>
              <button type="button" className="small" onClick={addJump}>
                {t("Añadir un salto SSH antes del servidor")}
              </button>
            </div>
          )}
          {p.ssh.jumps.length > 0 && <p className="muted">{t("Servidor SSH final (el que alcanza la base de datos):")}</p>}
          <SshHopFields
            hop={p.ssh}
            saved={initial?.ssh}
            unknownKey={unknownKey?.hop === null ? unknownKey.fp : null}
            onChange={setSsh}
          />
        </>
      )}
    </>
  );

  return (
    <div className="modal-backdrop" onMouseDown={onClose}>
      <div className="modal" onMouseDown={(e) => e.stopPropagation()}>
        <h2>{initial ? t("Editar conexión") : t("Nueva conexión")}</h2>
        {!initial && (
          <>
            <div className="engine-pick" role="radiogroup" aria-label={t("Categoría")}>
              {CATEGORIES.map((c) => (
                <button
                  key={c.id}
                  type="button"
                  role="radio"
                  aria-checked={category === c.id}
                  className={category === c.id ? "active" : ""}
                  onClick={() => chooseCategory(c.id)}
                >
                  {t(c.label)}
                </button>
              ))}
            </div>
            <div className="engine-pick" role="radiogroup" aria-label={t("Motor")}>
              {enginesOf(category).map((e) => (
                <button
                  key={e.id}
                  type="button"
                  role="radio"
                  aria-checked={p.engine === e.id}
                  className={p.engine === e.id ? "active" : ""}
                  onClick={() => chooseEngine(e.id)}
                >
                  <EngineLogo id={e.id} size={20} /> {e.label}
                </button>
              ))}
            </div>
          </>
        )}
        {!fileBased && (
          <label>
            {t("Cadena de conexión (opcional)")}
            <input
              autoComplete="off"
              spellCheck={false}
              placeholder={engineSpec(p.engine).uriExample}
              value={raw}
              onChange={(e) => setRaw(e.target.value)}
              onPaste={(e) => {
                e.preventDefault();
                applyString(e.clipboardData.getData("text"));
              }}
              onBlur={() => applyString(raw)}
              onKeyDown={(e) => e.key === "Enter" && applyString(raw)}
            />
          </label>
        )}
        <label>
          {t("Nombre")}
          <input value={p.name} placeholder={finalName} onChange={(e) => set("name", e.target.value)} />
        </label>
        {fileBased && (
          <>
            <div className="row">
              <label className="grow">
                {t("Archivo de la base de datos")}
                <input
                  value={p.sqlite.path}
                  spellCheck={false}
                  placeholder={t("Ruta completa del archivo .db o .sqlite")}
                  onChange={(e) => setSqlite(e.target.value)}
                />
              </label>
              <button type="button" className="browse" onClick={() => void chooseFile()} disabled={busy}>
                {t("Elegir…")}
              </button>
            </div>
            <p className="muted">
              {t("SQLite no necesita servidor: Hyrax lleva el motor dentro. Elige un archivo que ya exista; Hyrax no crea bases de datos nuevas.")}
            </p>
          </>
        )}
        {!fileBased && (
          <>
        <div className="row">
          <label className="grow">
            Host
            <input value={p.host} onChange={(e) => set("host", e.target.value)} />
          </label>
          <label className="port">
            {t("Puerto")}
            <input type="number" value={p.port} onChange={(e) => set("port", Number(e.target.value))} />
          </label>
        </div>
        {mongo && (
          <label>
            {t("Otros nodos del conjunto de réplicas (opcional, separados por comas)")}
            <input
              value={p.mongo.extraHosts}
              placeholder="host2:27017, host3:27017"
              onChange={(e) => setMongo("extraHosts", e.target.value)}
            />
          </label>
        )}
        {redis ? (
          <label>
            {t("Base numerada (0 por omisión)")}
            <input
              type="number"
              min={0}
              value={p.redis.db}
              onChange={(e) => setP((prev) => ({ ...prev, redis: { ...prev.redis, db: Number(e.target.value) } }))}
            />
          </label>
        ) : (
          <label>
            {mongo ? t("Base de datos (opcional)") : t("Base de datos")}
            <input value={p.database} onChange={(e) => set("database", e.target.value)} />
          </label>
        )}
        <div className="row">
          <label className="grow">
            {redis ? t("Usuario (opcional)") : t("Usuario")}
            <input
              value={p.user}
              placeholder={redis ? t("Vacío = el usuario por omisión del servidor") : ""}
              onChange={(e) => set("user", e.target.value)}
            />
          </label>
          <label className="grow">
            {t("Contraseña")}
            <input
              type="password"
              autoComplete="off"
              value={p.password}
              placeholder={initial?.hasPassword ? t("Guardada en el sistema (vacío = conservar)") : ""}
              onChange={(e) => set("password", e.target.value)}
            />
          </label>
        </div>
        <label>
          {mongo ? "TLS" : "SSL"}
          <select value={p.sslMode} onChange={(e) => set("sslMode", e.target.value as ConnectionProfile["sslMode"])}>
            <option value="disable">{t("Desactivado")}</option>
            <option value="require">{t("Cifrado sin verificar el certificado")}</option>
            <option value="verify">{t("Cifrado y verificar el certificado (recomendado)")}</option>
          </select>
        </label>
        {p.sslMode === "require" && (
          <div className="alert alert-warn">
            <span>
              {t("Sin verificar el certificado, la conexión va cifrada pero no se comprueba con quién hablas: un intermediario podría suplantar al servidor. Úsalo solo en redes de confianza.")}
            </span>
          </div>
        )}
        {p.sslMode === "verify" && p.engine === "redis" && p.ssh.enabled && (
          <div className="alert alert-error">
            <span>
              {t("Con un túnel SSH no se puede verificar el certificado TLS de Redis: el túnel ya cifra y autentica el trayecto. Elige «Desactivado» o «Cifrado sin verificar».")}
            </span>
          </div>
        )}
        {p.engine === "redis" && p.sslMode !== "disable" && (
          <div className="row">
            <label className="grow">
              {t("Certificado del cliente (PEM, para TLS mutuo)")}
              <input
                value={p.redis.clientCertPath ?? ""}
                placeholder={t("Vacío = el servidor no pide identificar al cliente")}
                onChange={(e) => setP((prev) => ({ ...prev, redis: { ...prev.redis, clientCertPath: e.target.value.trim() === "" ? null : e.target.value } }))}
              />
            </label>
            <label className="grow">
              {t("Clave del cliente (PEM)")}
              <input
                value={p.redis.clientKeyPath ?? ""}
                onChange={(e) => setP((prev) => ({ ...prev, redis: { ...prev.redis, clientKeyPath: e.target.value.trim() === "" ? null : e.target.value } }))}
              />
            </label>
          </div>
        )}
        {p.sslMode === "verify" && (
          <label>
            {t("Certificado de la CA (archivo PEM, opcional)")}
            <input
              value={p.caCertPath ?? ""}
              placeholder={t("Vacío = usar las entidades de confianza del sistema")}
              onChange={(e) => set("caCertPath", e.target.value.trim() === "" ? null : e.target.value)}
            />
          </label>
        )}
        {mongo && (
          <div className="row">
            <label className="grow">
              {t("Base de autenticación")}
              <input
                value={p.mongo.authSource ?? ""}
                placeholder="admin"
                onChange={(e) => setMongo("authSource", e.target.value.trim() === "" ? null : e.target.value)}
              />
            </label>
            <label className="grow">
              {t("Conjunto de réplicas (opcional)")}
              <input
                value={p.mongo.replicaSet ?? ""}
                onChange={(e) => setMongo("replicaSet", e.target.value.trim() === "" ? null : e.target.value)}
              />
            </label>
          </div>
        )}
        {mongo && (
          <label className="check">
            <input
              type="checkbox"
              checked={p.mongo.directConnection}
              onChange={(e) => setMongo("directConnection", e.target.checked)}
            />
            <span>
              <strong>{t("Conexión directa a este nodo")}</strong>
              <small>{t("No descubre el resto del conjunto de réplicas. Útil si solo se llega a ese nodo.")}</small>
            </span>
          </label>
        )}
        {sshAllowed && sshBlock}
          </>
        )}
        <label className="check">
          <input type="checkbox" checked={p.readOnly} onChange={(e) => set("readOnly", e.target.checked)} />
          <span>
            <strong>{t("Abrir en modo solo lectura")}</strong>
            <small>
              {mongo
                ? t("Hyrax no lanzará operaciones de escritura. Es un guardarraíl: MongoDB no tiene solo lectura por sesión, así que la protección real es usar un usuario con el rol read.")
                : redis
                ? t("Hyrax no enviará órdenes de escritura. Es un guardarraíl: Redis no tiene solo lectura por sesión, así que la protección real es un usuario ACL con +@read.")
                : fileBased
                ? t("SQLite rechaza INSERT, UPDATE, DELETE y DDL en la sesión (lo aplica el propio motor). Puedes habilitar escritura después desde el editor SQL.")
                : t("Postgres rechaza INSERT, UPDATE, DELETE y DDL en la sesión. Puedes habilitar escritura después desde el editor SQL.")}
            </small>
          </span>
        </label>
        <label className="check">
          <input type="checkbox" checked={p.production} onChange={(e) => markProduction(e.target.checked)} />
          <span>
            <strong>{t("Marcar como producción")}</strong>
            <small>
              {redis
                ? t("Resalta la conexión en rojo en toda la interfaz y exige escribir la dirección del servidor para habilitar la escritura.")
                : t("Resalta la conexión en rojo en toda la interfaz y exige escribir el nombre de la base para habilitar la escritura.")}
            </small>
          </span>
        </label>
        {checksAccess && <WriteAccessNotice checking={checking} result={current} disabled={!valid || busy} onCheck={() => void checkAccess(p)} />}
        {message && <div className={"alert " + (message.ok ? "alert-ok" : "alert-error")}>{message.text}</div>}
        <div className="modal-actions">
          <button onClick={test} disabled={!valid || busy}>
            {t("Probar")}
          </button>
          <span className="spacer" />
          <button onClick={onClose}>{t("Cancelar")}</button>
          <button className="primary" onClick={save} disabled={!canSave || busy} title={valid && !canSave ? t("Pulsa Probar y confía en la huella del servidor SSH") : undefined}>
            {t("Guardar")}
          </button>
        </div>
      </div>
    </div>
  );
}

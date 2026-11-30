import type { ConnectionProfile, Engine } from "../api";
import { ENGINES, engineSpec } from "../engines";
import { t } from "../i18n";
import { recentIds, sortByRecent } from "../recent";
import Icon from "./Icon";

interface Props {
  profiles: ConnectionProfile[];
  onNew: (engine: Engine) => void;
  onImport: () => void;
  onOpen: (profile: ConnectionProfile) => void;
  logo: string;
}

/** Pantalla de inicio: una lista simple y rápida, sin tarjetas pesadas ni imágenes por conexión. */
export default function StartScreen({ profiles, onNew, onImport, onOpen, logo }: Props) {
  const ordered = sortByRecent(profiles, recentIds());
  return (
    <div className="start">
      <div className="start-head">
        <img className="start-logo" src={logo} alt="" />
        <div>
          <h1>Hyrax Studio</h1>
          <p>{t("Cliente de bases de datos de escritorio")}</p>
        </div>
      </div>

      <div className="start-new">
        {ENGINES.map((e, i) => (
          <button key={e.id} className={i === 0 ? "primary" : undefined} onClick={() => onNew(e.id)}>
            <Icon name="plus" size={13} /> {t("Nueva conexión {engine}", { engine: e.label })}
          </button>
        ))}
        <button onClick={onImport} title={t("Lee un data-sources.json de DBeaver o un servers.json de pgAdmin. No importa contraseñas.")}>
          <Icon name="download" size={13} /> {t("Importar de DBeaver o pgAdmin…")}
        </button>
      </div>

      <h2 className="start-title">{t("Conexiones")}</h2>
      {ordered.length === 0 ? (
        <p className="start-empty">
          {t("Todavía no hay conexiones. Crea una con los botones de arriba; también puedes pegar una cadena de conexión en el formulario y se detecta el motor.")}{" "}
          <code>postgresql://…</code> <code>mongodb://…</code>
        </p>
      ) : (
        <ul className="start-list">
          {ordered.map((p) => (
            <li key={p.id}>
              <button
                className="start-item"
                onClick={() => onOpen(p)}
                aria-label={t("Conectar con {name}", { name: p.name })}
                title={t("Conectar con {name}", { name: p.name })}
              >
                <span className={"engine-badge engine-" + (p.engine ?? "postgres")}>
                  {engineSpec(p.engine).label}
                </span>
                <span className="start-name">{p.name}</span>
                <span className="start-detail">
                  {p.user ? `${p.user}@` : ""}
                  {p.host}
                </span>
                {p.production && <span className="tag tag-danger">PROD</span>}
              </button>
            </li>
          ))}
        </ul>
      )}
      <p className="start-hint">
        <Icon name="lock" size={12} /> {t("Las conexiones nuevas abren en modo solo lectura.")} <kbd>Ctrl</kbd>+
        <kbd>{t("Mayús")}</kbd>+<kbd>A</kbd> {t("abre los comandos")}
      </p>
    </div>
  );
}

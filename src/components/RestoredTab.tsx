import { useState } from "react";
import Icon from "./Icon";
import { t } from "../i18n";

interface Props {
  name: string;
  /** La conexión todavía existe. */
  known: boolean;
  production: boolean;
  /** El texto del editor SQL, a la vista para poder copiarlo sin conectar. */
  text?: string;
  onConnect: () => Promise<void>;
}

/** Una pestaña de la sesión anterior: nada se conecta ni se consulta hasta que se pide. */
export default function RestoredTab({ name, known, production, text, onConnect }: Props) {
  const [busy, setBusy] = useState(false);
  return (
    <div className={"tab-body restored-tab" + (production ? " is-prod" : "")}>
      <p>{known ? t("Pestaña de la sesión anterior. Conecta a {name} para verla.", { name }) : t("La conexión de esta pestaña ya no existe.")}</p>
      {known && (
        <button
          className="primary"
          disabled={busy}
          onClick={() => {
            setBusy(true);
            void onConnect().finally(() => setBusy(false));
          }}
        >
          <Icon name="plug" size={13} /> {t("Conectar y abrir")}
        </button>
      )}
      {text !== undefined && <pre>{text}</pre>}
    </div>
  );
}

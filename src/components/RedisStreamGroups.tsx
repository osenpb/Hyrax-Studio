import { useCallback, useEffect, useState } from "react";
import { api, errorText, type KvKey, type KvMutation, type KvStreamConsumer, type KvStreamGroup, type KvStreamPending } from "../api";
import { formatDuration } from "../kv";
import Icon from "./Icon";
import KvPrompt, { type PromptField } from "./KvPrompt";
import KvTable from "./KvTable";
import { t } from "../i18n";

interface Props {
  profileId: string;
  db: number;
  keyRef: KvKey;
  canWrite: boolean;
  writeTitle?: string;
}

interface Dialog {
  title: string;
  fields: PromptField[];
  submit: string;
  danger?: boolean;
  note?: string;
  onSubmit: (values: Record<string, string>) => Promise<void>;
}

/** Grupos de consumidores de un stream: quién lee, cuántas entradas esperan confirmación y cómo gestionarlas. */
export default function RedisStreamGroups({ profileId, db, keyRef, canWrite, writeTitle }: Props) {
  const [groups, setGroups] = useState<KvStreamGroup[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<string | null>(null);
  const [consumers, setConsumers] = useState<KvStreamConsumer[]>([]);
  const [pending, setPending] = useState<KvStreamPending[]>([]);
  const [dialog, setDialog] = useState<Dialog | null>(null);

  const load = useCallback(async () => {
    setError(null);
    try {
      setGroups(await api.kvStreamGroups(profileId, db, keyRef));
    } catch (e) {
      setError(errorText(e));
    }
  }, [profileId, db, keyRef]);

  const loadDetail = useCallback(
    async (group: string) => {
      try {
        const [c, p] = await Promise.all([api.kvStreamConsumers(profileId, db, keyRef, group), api.kvStreamPending(profileId, db, keyRef, group, 100)]);
        setConsumers(c);
        setPending(p);
      } catch (e) {
        setError(errorText(e));
      }
    },
    [profileId, db, keyRef],
  );

  useEffect(() => {
    void load();
  }, [load]);

  const apply = async (mutation: KvMutation) => {
    await api.kvApply(profileId, db, keyRef, mutation);
    await load();
    if (open) await loadDetail(open);
  };
  const run = (mutation: KvMutation) => () => {
    setError(null);
    apply(mutation).catch((e) => setError(errorText(e)));
  };

  const toggle = (name: string) => {
    if (open === name) {
      setOpen(null);
      return;
    }
    setOpen(name);
    setConsumers([]);
    setPending([]);
    void loadDetail(name);
  };

  const createGroup = () =>
    setDialog({
      title: t("Nuevo grupo de consumidores"),
      note: t("Desde dónde empieza a leer: $ = solo las entradas nuevas, 0 = todo el historial, o un id concreto."),
      fields: [
        { name: "group", label: t("Nombre del grupo") },
        { name: "id", label: t("Empezar en"), value: "$" },
      ],
      submit: t("Crear"),
      onSubmit: (v) => apply({ op: "streamGroupCreate", group: v.group.trim(), id: v.id.trim() }),
    });

  const setId = (group: KvStreamGroup) =>
    setDialog({
      title: t("Mover el punto de lectura de {name}", { name: group.name }),
      note: t("Las entradas posteriores a este id se volverán a entregar al grupo. Las pendientes no cambian."),
      fields: [{ name: "id", label: t("Nuevo id"), value: group.lastDeliveredId }],
      submit: t("Mover"),
      danger: true,
      onSubmit: (v) => apply({ op: "streamGroupSetId", group: group.name, id: v.id.trim() }),
    });

  const destroy = (group: KvStreamGroup) =>
    setDialog({
      title: t("Eliminar el grupo {name}", { name: group.name }),
      note: t("Se pierden sus consumidores y las {n} entradas pendientes de confirmar. Las entradas del stream no se borran.", { n: group.pending }),
      fields: [],
      submit: t("Eliminar grupo"),
      danger: true,
      onSubmit: async () => {
        if (open === group.name) setOpen(null);
        await apply({ op: "streamGroupDestroy", group: group.name });
      },
    });

  const dropConsumer = (group: string, consumer: KvStreamConsumer) =>
    setDialog({
      title: t("Eliminar el consumidor {name}", { name: consumer.name }),
      note: t("Sus {n} entradas pendientes dejan de tener dueño.", { n: consumer.pending }),
      fields: [],
      submit: t("Eliminar consumidor"),
      danger: true,
      onSubmit: () => apply({ op: "streamConsumerDelete", group, consumer: consumer.name }),
    });

  const button = (label: string, onClick: () => void, danger = false) => (
    <button className={"ghost icon-btn" + (danger ? " danger-hover" : "")} title={canWrite ? label : writeTitle} aria-label={label} disabled={!canWrite} onClick={onClick}>
      <Icon name={danger ? "trash" : "edit"} size={13} />
    </button>
  );

  return (
    <section className="kv-groups" aria-label={t("Grupos de consumidores")}>
      <h3>{t("Grupos de consumidores")}</h3>
      {error && <div className="alert alert-error">{error}</div>}
      {groups && groups.length === 0 && <p className="muted">{t("Este stream no tiene grupos.")}</p>}
      {groups && groups.length > 0 && (
        <KvTable
          head={[t("Grupo"), t("Consumidores"), t("Pendientes"), t("Último id entregado"), t("Atraso")]}
          rows={groups.map((g) => ({
            key: g.name,
            cells: [g.name, String(g.consumers), String(g.pending), g.lastDeliveredId, g.lag === null ? "—" : String(g.lag)],
            actions: (
              <>
                <button className="ghost" aria-expanded={open === g.name} onClick={() => toggle(g.name)}>
                  {open === g.name ? t("Ocultar") : t("Detalle")}
                </button>
                {button(t("Mover el punto de lectura"), () => setId(g))}
                {button(t("Eliminar el grupo"), () => destroy(g), true)}
              </>
            ),
          }))}
        />
      )}
      {open && (
        <div className="kv-group-detail" aria-label={t("Detalle del grupo {name}", { name: open })}>
          <h4>{t("Consumidores")}</h4>
          <KvTable
            head={[t("Consumidor"), t("Pendientes"), t("Inactivo")]}
            rows={consumers.map((c) => ({
              key: c.name,
              cells: [c.name, String(c.pending), formatDuration(c.idleMs)],
              actions: button(t("Eliminar el consumidor"), () => dropConsumer(open, c), true),
            }))}
          />
          <h4>{t("Entradas pendientes de confirmar")}</h4>
          <KvTable
            head={[t("Id"), t("Consumidor"), t("Inactiva"), t("Entregas")]}
            rows={pending.map((p) => ({
              key: p.id,
              cells: [p.id, p.consumer, formatDuration(p.idleMs), String(p.deliveries)],
              actions: (
                <button className="ghost" disabled={!canWrite} title={canWrite ? t("Confirmar (XACK)") : writeTitle} onClick={run({ op: "streamAck", group: open, ids: [p.id] })}>
                  {t("Confirmar")}
                </button>
              ),
            }))}
          />
        </div>
      )}
      <div>
        <button disabled={!canWrite} title={writeTitle} onClick={createGroup}>
          <Icon name="plus" size={13} /> {t("Nuevo grupo")}
        </button>
      </div>
      {dialog && <KvPrompt {...dialog} onClose={() => setDialog(null)} />}
    </section>
  );
}

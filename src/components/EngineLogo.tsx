import { ENGINE_LOGOS } from "../engineLogos";

interface Props {
  /** Identificador del motor (`postgres`, `redis`, `mysql`…). Sin logo conocido se dibuja un monograma. */
  id: string;
  size?: number;
  /** Apagado (en gris) para los motores que todavía no están disponibles. */
  muted?: boolean;
}

const MONOGRAMS: Record<string, string> = { sqlserver: "SQL" };

/** El logo de un motor sobre una ficha clara: así se ve igual de bien con el tema claro y con el oscuro. */
export default function EngineLogo({ id, size = 40, muted }: Props) {
  const logo = ENGINE_LOGOS[id];
  return (
    <span className={"engine-logo" + (muted ? " muted" : "")} style={{ width: size, height: size }} aria-hidden="true">
      {logo ? (
        <svg viewBox="0 0 24 24" width={Math.round(size * 0.62)} height={Math.round(size * 0.62)} focusable="false">
          <path d={logo.path} fill={logo.color} />
        </svg>
      ) : (
        <span className="engine-logo-mono" style={{ fontSize: Math.round(size * 0.3) }}>
          {MONOGRAMS[id] ?? id.slice(0, 2).toUpperCase()}
        </span>
      )}
    </span>
  );
}

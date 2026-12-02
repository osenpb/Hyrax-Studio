type Cell = string | null;

export interface CellStats {
  cells: number;
  nulls: number;
  /** Solo si todos los valores que no son NULL son números. */
  numbers: { sum: string; avg: string; min: string; max: string } | null;
}

const DECIMAL = /^-?\d+(\.\d+)?$/;
const NUMBER = /^-?\d+(\.\d+)?([eE][+-]?\d+)?$/;
const AVG_EXTRA_DIGITS = 4;

/** `n / 10^scale` escrito con sus decimales, sin ceros de relleno. */
function unscale(n: bigint, scale: number): string {
  const negative = n < 0n;
  const digits = (negative ? -n : n).toString().padStart(scale + 1, "0");
  const whole = digits.slice(0, digits.length - scale);
  const fraction = digits.slice(digits.length - scale).replace(/0+$/, "");
  return (negative ? "-" : "") + whole + (fraction ? `.${fraction}` : "");
}

/**
 * Cuenta, suma, promedio, mínimo y máximo de las celdas elegidas. Los decimales se suman con enteros grandes para
 * que los importes salgan exactos (0,1 + 0,2 da 0,3); con notación científica se usa coma flotante.
 */
export function cellStats(values: Cell[]): CellStats {
  const present = values.filter((v): v is string => v !== null);
  const base = { cells: values.length, nulls: values.length - present.length };
  if (present.length === 0 || !present.every((v) => NUMBER.test(v))) return { ...base, numbers: null };

  if (present.every((v) => DECIMAL.test(v))) {
    const scale = Math.max(...present.map((v) => v.split(".")[1]?.length ?? 0));
    const scaled = present.map((v) => {
      const [whole, fraction = ""] = v.split(".");
      return BigInt(whole + fraction.padEnd(scale, "0"));
    });
    const sum = scaled.reduce((a, b) => a + b, 0n);
    const count = BigInt(scaled.length);
    const wide = sum * 10n ** BigInt(AVG_EXTRA_DIGITS);
    const half = wide < 0n ? -(count / 2n) : count / 2n;
    const at = (pick: (a: bigint, b: bigint) => boolean) => scaled.reduce((a, b) => (pick(b, a) ? b : a));
    return {
      ...base,
      numbers: {
        sum: unscale(sum, scale),
        avg: unscale((wide + half) / count, scale + AVG_EXTRA_DIGITS),
        min: unscale(at((x, y) => x < y), scale),
        max: unscale(at((x, y) => x > y), scale),
      },
    };
  }

  const numbers = present.map(Number);
  const sum = numbers.reduce((a, b) => a + b, 0);
  return {
    ...base,
    numbers: {
      sum: String(sum),
      avg: String(sum / numbers.length),
      min: String(numbers.reduce((a, b) => Math.min(a, b))),
      max: String(numbers.reduce((a, b) => Math.max(a, b))),
    },
  };
}

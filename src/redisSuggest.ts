// Autocompletado de la consola de Redis: nombres de orden y, después, claves ya conocidas (una muestra leída con SCAN).
// No ofrece las órdenes que la consola bloquea siempre (FLUSHALL, CONFIG, EVAL, KEYS…): sugerirlas solo llevaría a un rechazo.

import { t } from "./i18n";
import type { SuggestResult } from "./mongoSuggest";

/** Órdenes habituales por grupo; la ayuda completa de cada una la da el servidor con `COMMAND DOCS`. */
export const COMMANDS: Record<string, string[]> = {
  string: ["APPEND", "DECR", "DECRBY", "GET", "GETDEL", "GETEX", "GETRANGE", "GETSET", "INCR", "INCRBY", "INCRBYFLOAT", "LCS", "MGET", "MSET", "MSETNX", "PSETEX", "SET", "SETEX", "SETNX", "SETRANGE", "STRLEN", "SUBSTR"],
  hash: ["HDEL", "HEXISTS", "HGET", "HGETALL", "HINCRBY", "HINCRBYFLOAT", "HKEYS", "HLEN", "HMGET", "HMSET", "HRANDFIELD", "HSCAN", "HSET", "HSETNX", "HSTRLEN", "HVALS"],
  list: ["LINDEX", "LINSERT", "LLEN", "LMOVE", "LPOP", "LPOS", "LPUSH", "LPUSHX", "LRANGE", "LREM", "LSET", "LTRIM", "RPOP", "RPUSH", "RPUSHX"],
  set: ["SADD", "SCARD", "SDIFF", "SDIFFSTORE", "SINTER", "SINTERCARD", "SINTERSTORE", "SISMEMBER", "SMEMBERS", "SMISMEMBER", "SMOVE", "SPOP", "SRANDMEMBER", "SREM", "SSCAN", "SUNION", "SUNIONSTORE"],
  zset: ["ZADD", "ZCARD", "ZCOUNT", "ZDIFF", "ZINCRBY", "ZINTER", "ZLEXCOUNT", "ZMSCORE", "ZPOPMAX", "ZPOPMIN", "ZRANDMEMBER", "ZRANGE", "ZRANGEBYLEX", "ZRANGEBYSCORE", "ZRANK", "ZREM", "ZREMRANGEBYRANK", "ZREMRANGEBYSCORE", "ZREVRANGE", "ZREVRANGEBYSCORE", "ZREVRANK", "ZSCAN", "ZSCORE", "ZUNION"],
  stream: ["XACK", "XADD", "XAUTOCLAIM", "XCLAIM", "XDEL", "XGROUP", "XINFO", "XLEN", "XPENDING", "XRANGE", "XREAD", "XREADGROUP", "XREVRANGE", "XTRIM"],
  keys: ["COPY", "DEL", "DUMP", "EXISTS", "EXPIRE", "EXPIREAT", "EXPIRETIME", "OBJECT", "PERSIST", "PEXPIRE", "PEXPIREAT", "PEXPIRETIME", "PTTL", "RANDOMKEY", "RENAME", "RENAMENX", "RESTORE", "SCAN", "SORT", "SORT_RO", "TOUCH", "TTL", "TYPE", "UNLINK"],
  bits: ["BITCOUNT", "BITFIELD", "BITOP", "BITPOS", "GETBIT", "SETBIT"],
  other: ["COMMAND", "DBSIZE", "ECHO", "GEOADD", "GEODIST", "GEOHASH", "GEOPOS", "GEOSEARCH", "INFO", "MEMORY", "PFADD", "PFCOUNT", "PFMERGE", "PING", "PUBLISH", "PUBSUB", "TIME"],
};

const ALL = Object.entries(COMMANDS)
  .flatMap(([group, names]) => names.map((name) => ({ name, group })))
  .sort((a, b) => a.name.localeCompare(b.name));

const MAX_ITEMS = 30;

/** Dónde empieza y acaba la palabra bajo el cursor, y cuántas palabras la preceden (ignorando las comillas abiertas). */
export function wordAt(text: string, caret: number): { from: number; to: number; index: number; word: string } {
  let from = caret;
  while (from > 0 && !/\s/.test(text[from - 1])) from--;
  let to = caret;
  while (to < text.length && !/\s/.test(text[to])) to++;
  const index = text.slice(0, from).trim() === "" ? 0 : text.slice(0, from).trim().split(/\s+/).length;
  return { from, to, index, word: text.slice(from, caret) };
}

/**
 * Sugerencias para el texto y el cursor. La primera palabra completa órdenes; las demás, claves conocidas.
 * `force` (Ctrl+Espacio) sugiere aunque no haya nada escrito.
 */
export function suggestRedis(text: string, caret: number, force: boolean, keys: readonly string[]): SuggestResult | null {
  const { from, to, index, word } = wordAt(text, caret);
  // Dentro de unas comillas no se sugiere: lo escrito es un valor, no una clave.
  if (word.startsWith('"') || word.startsWith("'")) return null;
  if (index === 0) {
    if (!word && !force) return null;
    const prefix = word.toUpperCase();
    const items = ALL.filter((c) => c.name.startsWith(prefix))
      .slice(0, MAX_ITEMS)
      .map((c) => ({ label: c.name, insert: c.name + " ", detail: c.group }));
    // Si ya está escrita completa y es la única, no hay nada que completar.
    if (items.length === 1 && items[0].label === prefix && !force) return null;
    return items.length ? { items, from, to } : null;
  }
  if (!word && !force) return null;
  const items = keys
    .filter((k) => k.startsWith(word) && k !== word && !/\s/.test(k))
    .slice(0, MAX_ITEMS)
    .map((k) => ({ label: k, insert: k + " ", detail: t("clave") }));
  return items.length ? { items, from, to } : null;
}

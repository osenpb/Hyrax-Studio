import type { KvKeyItem } from "./api";

/** Separador de «carpetas» en los nombres de clave (`user:1:name`). */
export const KEY_SEPARATOR = ":";

export type TreeEntry =
  | { type: "folder"; path: string; name: string; depth: number; count: number }
  | { type: "key"; item: KvKeyItem; name: string; depth: number };

export interface Folder {
  name: string;
  path: string;
  folders: Map<string, Folder>;
  keys: KvKeyItem[];
  count: number;
}

const newFolder = (name: string, path: string): Folder => ({ name, path, folders: new Map(), keys: [], count: 0 });

/**
 * Agrupa las claves cargadas por carpetas según el separador. Una clave sin separador, o con el separador al principio o
 * al final (`:a`, `a:`, `a::b`), no crea carpetas vacías: queda en la carpeta donde se pueda nombrar sin ambigüedad.
 * Las carpetas van primero, ordenadas por nombre; luego las claves de ese nivel.
 */
export function buildKeyTree(keys: KvKeyItem[], separator = KEY_SEPARATOR): Folder {
  const root = newFolder("", "");
  for (const item of keys) {
    const parts = item.key.split(separator);
    // Solo se hacen carpetas con segmentos no vacíos, y el último segmento es siempre el nombre de la clave.
    const folderParts: string[] = [];
    let ok = parts.length > 1;
    for (let i = 0; ok && i < parts.length - 1; i++) {
      if (parts[i] === "") ok = false;
      else folderParts.push(parts[i]);
    }
    if (!ok || parts[parts.length - 1] === "") {
      root.keys.push(item);
      root.count++;
      continue;
    }
    let node = root;
    node.count++;
    let path = "";
    for (const part of folderParts) {
      path = path ? path + separator + part : part;
      let next = node.folders.get(part);
      if (!next) {
        next = newFolder(part, path);
        node.folders.set(part, next);
      }
      next.count++;
      node = next;
    }
    node.keys.push(item);
  }
  return root;
}

/** Las filas visibles, en orden, según qué carpetas están abiertas. `base` es la profundidad de la primera fila. */
export function flattenKeyTree(root: Folder, open: ReadonlySet<string>, base: number, separator = KEY_SEPARATOR): TreeEntry[] {
  const out: TreeEntry[] = [];
  const walk = (folder: Folder, depth: number) => {
    const folders = [...folder.folders.values()].sort((a, b) => a.name.localeCompare(b.name));
    for (const child of folders) {
      out.push({ type: "folder", path: child.path, name: child.name, depth, count: child.count });
      if (open.has(child.path)) walk(child, depth + 1);
    }
    const keys = [...folder.keys].sort((a, b) => a.key.localeCompare(b.key));
    for (const item of keys) {
      const name = folder.path ? item.key.slice(folder.path.length + separator.length) : item.key;
      out.push({ type: "key", item, name, depth });
    }
  };
  walk(root, base);
  return out;
}

/** Claves de una carpeta y sus subcarpetas, entre las ya cargadas (para el patrón de borrado y el contador). */
export const folderPattern = (path: string, separator = KEY_SEPARATOR) => escapeGlob(path + separator) + "*";

/** Escapa los caracteres especiales de un patrón `MATCH` de Redis (`* ? [ ] \`) para buscar el texto tal cual. */
export function escapeGlob(text: string): string {
  return text.replace(/[\\*?[\]]/g, (c) => "\\" + c);
}

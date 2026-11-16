import { save } from "@tauri-apps/plugin-dialog";
import type { ExportFormat, MongoExportFormat } from "./api";
import { t } from "./i18n";

const FILTERS: Record<ExportFormat | MongoExportFormat, { name: string; extensions: string[] }> = {
  ndjson: { name: "NDJSON", extensions: ["ndjson"] },
  csv: { name: "CSV", extensions: ["csv"] },
  json: { name: "JSON", extensions: ["json"] },
  sql: { name: "SQL", extensions: ["sql"] },
};

export async function askExportPath(baseName: string, format: ExportFormat | MongoExportFormat): Promise<string | null> {
  const safe = baseName.replace(/[\\/:*?"<>|]/g, "_");
  const path = await save({
    title: t("Exportar resultado"),
    defaultPath: `${safe}.${FILTERS[format].extensions[0]}`,
    filters: [FILTERS[format]],
  });
  if (!path) return null;
  const extension = `.${FILTERS[format].extensions[0]}`;
  return path.toLowerCase().endsWith(extension) ? path : path + extension;
}

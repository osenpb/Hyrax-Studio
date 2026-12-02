import { api, type Engine } from "./api";

/**
 * Registro de motores de la interfaz: lo puramente visual (nombre, puerto y valores por omisión, categoría).
 * Lo que cada motor sabe hacer viene del backend (`engine_catalog`, fuente única de las capacidades) y se
 * consulta con `engineCan`; las pantallas no deben preguntar «¿es PostgreSQL?» sino «¿puede hacer esto?».
 */

export type EngineCategory = "relational" | "document" | "keyvalue";

/** Debe coincidir con `Capability` de `src-tauri/src/engines.rs` (en snake_case). */
export type Capability =
  | "sql"
  | "schemas"
  | "row_editing"
  | "schema_tools"
  | "operations"
  | "explain"
  | "indexes"
  | "import"
  | "export"
  | "shell"
  | "read_only_session"
  | "cancel"
  | "ssh_tunnel"
  | "database_admin"
  | "manual_transaction"
  | "sql_check";

export interface EngineInfo {
  id: Engine;
  category: EngineCategory;
  capabilities: Capability[];
}

export interface EngineSpec {
  id: Engine;
  category: EngineCategory;
  label: string;
  /** 0 en los motores de archivo, que no tienen puerto. */
  defaultPort: number;
  /** La conexión es un archivo (sin host, puerto, usuario, contraseña, TLS ni túnel): el formulario pide la ruta. */
  fileBased?: boolean;
  defaultDatabase: string;
  defaultUser: string;
  /** Ejemplo de cadena de conexión para el campo de pegar. */
  uriExample: string;
}

/** Los textos de las categorías son claves de traducción: se pasan por `t()` al dibujarlos. */
export const CATEGORIES: { id: EngineCategory; label: string }[] = [
  { id: "relational", label: "Relacional" },
  { id: "document", label: "Documentos" },
  { id: "keyvalue", label: "Clave-valor" },
];

export const ENGINES: EngineSpec[] = [
  {
    id: "postgres",
    category: "relational",
    label: "PostgreSQL",
    defaultPort: 5432,
    defaultDatabase: "postgres",
    defaultUser: "postgres",
    uriExample: "postgresql://usuario:clave@host:5432/base?sslmode=verify-full",
  },
  {
    id: "mongodb",
    category: "document",
    label: "MongoDB",
    defaultPort: 27017,
    defaultDatabase: "",
    defaultUser: "",
    uriExample: "mongodb://usuario:clave@host:27017/base",
  },
  {
    id: "sqlite",
    category: "relational",
    label: "SQLite",
    fileBased: true,
    defaultPort: 0,
    defaultDatabase: "",
    defaultUser: "",
    uriExample: "",
  },
  {
    id: "redis",
    category: "keyvalue",
    label: "Redis",
    defaultPort: 6379,
    defaultDatabase: "",
    // Redis usa el usuario «default» si no se indica ninguno.
    defaultUser: "",
    uriExample: "redis://usuario:clave@host:6379/0",
  },
];

/** Motores que todavía no se pueden usar pero están en el plan: la pantalla de inicio los muestra como «Próximamente». */
export interface UpcomingEngine {
  id: "mysql" | "mariadb" | "sqlserver";
  label: string;
  category: EngineCategory;
}

export const UPCOMING_ENGINES: UpcomingEngine[] = [
  { id: "mysql", label: "MySQL", category: "relational" },
  { id: "mariadb", label: "MariaDB", category: "relational" },
  { id: "sqlserver", label: "SQL Server", category: "relational" },
];

/** El nombre de una categoría (clave de traducción: se pasa por `t()` al dibujarlo). */
export const categoryLabel = (id: EngineCategory): string => CATEGORIES.find((c) => c.id === id)?.label ?? id;

/** Los perfiles guardados antes de existir el campo `engine` son PostgreSQL. */
export const engineSpec = (engine: Engine | undefined): EngineSpec =>
  ENGINES.find((e) => e.id === engine) ?? ENGINES[0];

export const categoryOf = (engine: Engine | undefined): EngineCategory => engineSpec(engine).category;

export const enginesOf = (category: EngineCategory): EngineSpec[] => ENGINES.filter((e) => e.category === category);

let catalog: Partial<Record<Engine, Capability[]>> = {};

export function setEngineCatalog(list: EngineInfo[]) {
  catalog = Object.fromEntries(list.map((e) => [e.id, e.capabilities]));
}

/** Pide el catálogo al backend; si falla, las capacidades quedan vacías y no se muestra lo que dependa de ellas. */
export async function loadEngineCatalog(): Promise<void> {
  try {
    setEngineCatalog(await api.engineCatalog());
  } catch {
    catalog = {};
  }
}

export const engineCan = (engine: Engine | undefined, capability: Capability): boolean =>
  catalog[engineSpec(engine).id]?.includes(capability) ?? false;

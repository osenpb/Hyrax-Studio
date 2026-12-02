// El SQL de un usuario de solo lectura limitado a unos schemas, para dar a la IA una conexión que PostgreSQL mismo
// acota. Hyrax solo lo escribe: lo revisa y lo ejecuta un administrador. Un filtro hecho en la aplicación se podría
// saltar con una vista o una función; los permisos de la base, no.
import { t } from "./i18n";

const ident = (name: string) => `"${name.replace(/"/g, '""')}"`;
const literal = (value: string) => `'${value.replace(/'/g, "''")}'`;
/** Un nombre dentro de un comentario `--` no puede traer saltos de línea. */
const oneLine = (text: string) => text.replace(/[\r\n]+/g, " ");

export const PASSWORD_PLACEHOLDER = "CHANGE_THIS_PASSWORD";

export function readOnlyRoleScript(database: string, role: string, schemas: string[]): string {
  const user = ident(role);
  const list = schemas.map(ident).join(", ");
  const comment = (text: string) => `-- ${oneLine(text)}`;
  return [
    comment(t("Usuario de solo lectura limitado a: {schemas}", { schemas: schemas.join(", ") })),
    comment(t("Revísalo, cambia la contraseña y ejecútalo con un administrador, conectado a la base {database}.", { database })),
    `CREATE ROLE ${user} LOGIN PASSWORD '${PASSWORD_PLACEHOLDER}' NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT;`,
    `ALTER ROLE ${user} SET default_transaction_read_only = on;`,
    `GRANT CONNECT ON DATABASE ${ident(database)} TO ${user};`,
    `GRANT USAGE ON SCHEMA ${list} TO ${user};`,
    `GRANT SELECT ON ALL TABLES IN SCHEMA ${list} TO ${user};`,
    "",
    comment(t("Para las tablas que se creen después: solo vale para las que cree quien ejecute esta línea.")),
    `ALTER DEFAULT PRIVILEGES IN SCHEMA ${list} GRANT SELECT ON TABLES TO ${user};`,
    "",
    comment(t("Lo que este usuario aún puede ver: lo concedido a PUBLIC y los nombres del catálogo (no los datos).")),
    comment(t("Revisa las funciones que se ejecutan con permisos de su dueño, que podrían leer fuera de esos schemas:")),
    "SELECT n.nspname, p.proname FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace",
    `WHERE p.prosecdef AND n.nspname !~ '^pg_' AND n.nspname <> 'information_schema'`,
    `  AND has_schema_privilege(${literal(role)}, n.oid, 'USAGE') AND has_function_privilege(${literal(role)}, p.oid, 'EXECUTE');`,
    "",
  ].join("\n");
}

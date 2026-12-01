use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SslMode {
    #[default]
    Disable,
    Require,
    Verify,
}

/// Motor de la conexión. Los perfiles guardados antes de existir este campo son PostgreSQL.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    #[default]
    Postgres,
    Mongodb,
    Sqlite,
    Redis,
}

/// Ajustes propios de Redis. El host, el puerto, el usuario (ACL), la contraseña, el modo TLS y el certificado de la
/// CA son los campos comunes del perfil.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedisSettings {
    /// Base numerada que se abre al conectar (0 por omisión).
    #[serde(default)]
    pub db: u32,
    /// Certificado y clave del cliente (PEM) para TLS mutuo: el servidor pide identificar al cliente. Solo las rutas.
    #[serde(default)]
    pub client_cert_path: Option<String>,
    #[serde(default)]
    pub client_key_path: Option<String>,
}

/// Ajustes propios de SQLite: no hay servidor, la conexión es un archivo. El resto de campos del perfil
/// (host, puerto, usuario, contraseña, TLS) no se usan.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqliteSettings {
    /// Ruta del archivo de la base de datos.
    #[serde(default)]
    pub path: String,
}

/// Ajustes propios de MongoDB. El host y el puerto principales, el usuario, la contraseña, el modo TLS y
/// el certificado de la CA son los mismos campos del perfil que usa PostgreSQL.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MongoSettings {
    /// Otros nodos del conjunto de réplicas, separados por comas (`host2:27017,host3:27017`).
    #[serde(default)]
    pub extra_hosts: String,
    /// Base de datos donde se autentica el usuario (por omisión `admin`).
    #[serde(default)]
    pub auth_source: Option<String>,
    #[serde(default)]
    pub replica_set: Option<String>,
    #[serde(default)]
    pub direct_connection: bool,
}

/// Túnel SSH opcional. `secret` (frase de la clave o contraseña SSH) solo viaja de la interfaz al
/// backend; se guarda en el almacén del sistema y nunca en `profiles.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshSettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub key_path: Option<String>,
    /// Autenticar con un agente SSH (ssh-agent de OpenSSH o Pageant) en vez de clave o contraseña. La clave
    /// privada nunca sale del agente; Hyrax solo le pide firmar.
    #[serde(default)]
    pub use_agent: bool,
    /// Con agente: huella (`SHA256:…`) o comentario de la única identidad que se ofrece al servidor. Vacío =
    /// se prueban las del agente, hasta un máximo.
    #[serde(default)]
    pub agent_identity: Option<String>,
    #[serde(default)]
    pub fingerprint: Option<String>,
    #[serde(default)]
    pub secret: String,
    #[serde(default)]
    pub has_secret: bool,
    /// La interfaz lo activa para pedir que se olvide el secreto guardado (sin él, vacío = conservar).
    #[serde(default)]
    pub clear_secret: bool,
    /// Servidores SSH intermedios (ProxyJump), en orden: el primero es al que se llega por TCP y cada uno abre
    /// la conexión al siguiente. Cada salto lleva su propia huella y credenciales, y no tiene saltos propios.
    #[serde(default)]
    pub jumps: Vec<SshSettings>,
}

impl SshSettings {
    /// Copia sin ningún secreto (ni el de este servidor ni los de los saltos): lo que se puede guardar en disco.
    pub fn without_secrets(&self) -> SshSettings {
        SshSettings {
            secret: String::new(),
            has_secret: false,
            clear_secret: false,
            jumps: self.jumps.iter().map(SshSettings::without_secrets).collect(),
            ..self.clone()
        }
    }
}

fn default_ssh_port() -> u16 {
    22
}

impl Default for SshSettings {
    fn default() -> Self {
        SshSettings {
            enabled: false,
            host: String::new(),
            port: default_ssh_port(),
            user: String::new(),
            key_path: None,
            use_agent: false,
            agent_identity: None,
            fingerprint: None,
            secret: String::new(),
            has_secret: false,
            clear_secret: false,
            jumps: Vec::new(),
        }
    }
}

fn default_read_only() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionProfile {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub ssl_mode: SslMode,
    #[serde(default = "default_read_only")]
    pub read_only: bool,
    #[serde(default)]
    pub production: bool,
    #[serde(default)]
    pub ca_cert_path: Option<String>,
    #[serde(default)]
    pub has_password: bool,
    #[serde(default)]
    pub ssh: SshSettings,
    #[serde(default)]
    pub engine: Engine,
    #[serde(default)]
    pub mongo: MongoSettings,
    #[serde(default)]
    pub sqlite: SqliteSettings,
    #[serde(default)]
    pub redis: RedisSettings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterOp {
    Contains,
    Equals,
    NotEquals,
    StartsWith,
    Gt,
    Gte,
    Lt,
    Lte,
    IsNull,
    NotNull,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnFilter {
    pub column: String,
    pub op: FilterOp,
    #[serde(default)]
    pub value: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SortKey {
    pub column: String,
    pub descending: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    Csv,
    Json,
    Sql,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportResult {
    pub rows: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectInfo {
    pub version: String,
    pub read_only: bool,
}

/// Una sesión de PostgreSQL abierta de nuevo con las credenciales guardadas.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReconnectedSession {
    /// Clave de la sesión (`<id>::<base>`): no cambia, así las pestañas abiertas siguen funcionando.
    pub key: String,
    pub info: ConnectInfo,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReconnectFailure {
    pub database: String,
    pub error: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReconnectResult {
    pub reconnected: Vec<ReconnectedSession>,
    pub failed: Vec<ReconnectFailure>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaInfo {
    pub name: String,
    pub is_system: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompletionTable {
    pub schema: String,
    pub table: String,
    pub columns: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelationInfo {
    pub name: String,
    pub kind: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnInfo {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub default: Option<String>,
    pub is_primary_key: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultSet {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    pub total_rows: u64,
    pub truncated: bool,
    pub total_is_lower_bound: bool,
    pub affected: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryOutput {
    pub results: Vec<ResultSet>,
    pub elapsed_ms: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TablePage {
    pub result: ResultSet,
    pub estimated_rows: Option<i64>,
    pub elapsed_ms: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectRef {
    pub schema: String,
    pub name: String,
    pub kind: String,
    pub detail: Option<String>,
    pub oid: u32,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StructColumn {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub default: Option<String>,
    pub is_primary_key: bool,
    pub identity: Option<String>,
    pub generated: bool,
    pub collation: Option<String>,
    pub comment: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexInfo {
    pub name: String,
    pub definition: String,
    pub unique: bool,
    pub primary: bool,
    pub valid: bool,
    pub size_bytes: i64,
    pub backs_constraint: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConstraintInfo {
    pub name: String,
    pub kind: String,
    pub definition: String,
    pub validated: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForeignKey {
    pub name: String,
    pub schema: String,
    pub table: String,
    pub columns: Vec<String>,
    pub ref_schema: String,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
    pub on_update: String,
    pub on_delete: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TriggerInfo {
    pub name: String,
    pub definition: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableStats {
    pub estimated_rows: Option<i64>,
    pub total_bytes: Option<i64>,
    pub table_bytes: Option<i64>,
    pub index_bytes: Option<i64>,
    pub dead_tuples: Option<i64>,
    pub last_vacuum: Option<String>,
    pub last_analyze: Option<String>,
    pub seq_scans: Option<i64>,
    pub idx_scans: Option<i64>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableStructure {
    pub kind: String,
    pub comment: Option<String>,
    pub columns: Vec<StructColumn>,
    pub indexes: Vec<IndexInfo>,
    pub constraints: Vec<ConstraintInfo>,
    pub foreign_keys: Vec<ForeignKey>,
    pub referenced_by: Vec<ForeignKey>,
    pub triggers: Vec<TriggerInfo>,
    pub stats: TableStats,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub inserted: u64,
    pub rolled_back: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileContent {
    pub path: String,
    pub name: String,
    pub content: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_secrets_clears_the_secret_of_the_server_and_of_every_jump() {
        let hop = |secret: &str| SshSettings {
            host: "h".into(),
            secret: secret.into(),
            has_secret: true,
            clear_secret: true,
            ..Default::default()
        };
        let ssh = SshSettings { jumps: vec![hop("UNO"), hop("DOS")], ..hop("FINAL") };
        let json = serde_json::to_string(&ssh.without_secrets()).unwrap();
        for leaked in ["FINAL", "UNO", "DOS"] {
            assert!(!json.contains(leaked), "{json}");
        }
        assert!(ssh.without_secrets().jumps.iter().all(|j| !j.has_secret && !j.clear_secret && j.host == "h"));
    }

    #[test]
    fn profiles_saved_without_jumps_still_load() {
        let ssh: SshSettings = serde_json::from_str(r#"{"enabled":true,"host":"h","user":"u"}"#).unwrap();
        assert!(ssh.jumps.is_empty() && !ssh.use_agent);
    }
}

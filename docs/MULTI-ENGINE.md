# Design: several database engines

Status: **decisions taken, steps 1 to 4 of 9 done, step 6 (Redis) in progress** (written 2026-11-28; the user answered the open questions the same day; work started 2026-11-29). It fixes the problem, the architecture, what is shared and what is not, the order of work and the risks. The decisions are in section 7.

Goal: Hyrax Studio accepts more engines (relational, document and key-value now; graph and other specialised kinds much later; cloud as a way of connecting) by adding **a connection category** to the "New connection" flow and **an adapter per engine**, without copying logic that two engines really share. Cloud databases come after this, as variants of engines that already exist.

## 1. Where the code is today

PostgreSQL and MongoDB live side by side, with nothing in common but the saved profile:

| Layer | PostgreSQL | MongoDB | Shared |
|---|---|---|---|
| Profile | `ConnectionProfile` with an `engine` field (`postgres`, `mongodb`) | same struct, extra `mongo` block | yes |
| Sessions (Rust) | `Sessions.0: Mutex<HashMap<String, Arc<Session>>>` | `Sessions.1: Mutex<HashMap<String, Arc<MongoSession>>>` | no: two maps |
| Commands | 49 `#[tauri::command]` | 26 `mongo_*` | only profile, scripts and file commands |
| Session key | `profile::database` (one session per database) | profile id (one client per server) | no |
| Interface | `Sidebar` tree, `TableTab`, `SqlTab`, `DiagramTab`… | `MongoNode`, `MongoCollectionTab`, `MongoShellTab`… | start screen, connection dialog, palette |
| Branching on the engine | `profile.engine === "mongodb"` in `App.tsx`, `Sidebar.tsx`, `ConnectionDialog.tsx`, `StartScreen.tsx` (`onMongoSide`, `mongoConnected`, a folder per engine) | | |

A third engine copied with this pattern would add a third map, a third command prefix and a third set of branches. That is the cost this design removes.

## 2. Architecture

**Adapter behind a contract, one level per family, plus a capability descriptor.** Three layers:

```
UI (React)                     Backend (Rust)
─────────────────────────────  ─────────────────────────────────────────
engine registry                Engine trait            (what every engine does)
  └ category → engines           ├ RelationalEngine    (family contract)
  └ form per engine              │    ├ postgres adapter
  └ capabilities                 │    ├ sqlite adapter
shared screens per family        │    └ mysql adapter
  └ relational: grid, ER, …      ├ DocumentEngine      (family contract)
  └ document: viewer, schema…    │    └ mongodb adapter
  └ key-value: key browser…      └ KeyValueEngine      (family contract)
                                      └ redis adapter
```

1. **Core contract (`Engine`)**, the only thing every family shares: `connect`, `test`, `disconnect`, `cancel`, `version`, `capabilities`, and "list the first level of the tree" (databases or servers). Small on purpose.
2. **Family contract.** What a relational engine must answer so the relational screens work, and what a document engine must answer for the document screens. Shared logic is written **once, against this contract**, never against PostgreSQL.
3. **Adapter.** Translates one engine into its family's vocabulary: catalog queries, identifier quoting, types, pagination syntax, `EXPLAIN`. Only what really differs lives here.
4. **Capabilities.** Each engine declares what it supports; the interface shows or hides features from that list instead of asking "is this PostgreSQL?". Examples: `schemas`, `sql`, `explain`, `er`, `row_editing`, `views`, `triggers`, `indexes`, `roles`, `import`, `compare_schema`, `transactions`, `read_only_session`, `ssh_tunnel`.
5. **Dialect (Strategy)** inside a relational adapter for small differences between engines: quote an identifier, build `LIMIT/OFFSET`, cast to text, escape a literal. One adapter can be composed of a dialect plus catalog queries.

Why not one contract for everything: PostgreSQL and MongoDB share almost nothing beyond connecting and cancelling. A single contract would end up full of `Option` methods and "not supported" errors, which is the `if engine == …` problem moved into a trait. Two families keep each contract honest.

### Rust shape (sketch, to validate)

```rust
trait Engine: Send + Sync {
    fn kind(&self) -> EngineKind;                    // postgres, sqlite, mysql, mongodb…
    fn capabilities(&self) -> &'static [Capability];
    async fn version(&self) -> Result<String, String>;
    async fn cancel(&self) -> Result<(), String>;
}

trait RelationalEngine: Engine {
    fn dialect(&self) -> &dyn Dialect;
    async fn list_namespaces(&self) -> Result<Vec<Namespace>, String>;      // schemas (or "main" in SQLite)
    async fn list_relations(&self, ns: &str) -> Result<Vec<Relation>, String>;
    async fn columns(&self, ns: &str, rel: &str) -> Result<Vec<Column>, String>;
    async fn keys(&self, ns: &str, rel: &str) -> Result<TableKeys, String>;  // pk, fks, unique
    async fn page(&self, q: PageQuery) -> Result<Page, String>;              // filter, sort, offset
    async fn run(&self, sql: &str, opts: RunOptions) -> Result<Vec<ResultSet>, String>;
    async fn explain(&self, sql: &str, analyze: bool) -> Result<Plan, String>;   // if capable
    async fn apply(&self, ns: &str, rel: &str, changes: &ChangeSet) -> Result<ApplyResult, String>;
}

trait DocumentEngine: Engine {
    async fn list_databases(&self) -> Result<Vec<DatabaseInfo>, String>;
    async fn list_collections(&self, db: &str) -> Result<Vec<CollectionInfo>, String>;
    async fn find(&self, q: FindQuery) -> Result<Page, String>;
    async fn indexes(&self, db: &str, coll: &str) -> Result<Vec<IndexInfo>, String>;
    // …
}
```

Commands stop being per engine. A single `engine_*` set receives the connection id, looks the session up in **one** map (`HashMap<String, Arc<dyn Engine>>`) and downcasts to the family it needs. Frontend `api` keeps typed wrappers per family.

## 3. Shared and not shared

**Relational family (shared, written once):** data grid, per-column filters, sorting, pagination, SQL editor and its history/scripts/snippets, row editing by key with concurrency control, import (CSV/TSV/JSON) and export, ER diagram (layout, groups, image export), compare two tables, compare two pinned results, schema comparison (diff engine + script writer, with a dialect for the DDL), design review (rules that do not depend on the engine run everywhere; engine-specific rules are declared by the adapter), autocomplete (identifiers from the catalog, keywords from the dialect).

**Document family (shared):** document viewer and the mongosh-style rendering, quick filter bar, schema by sampling, index view, export, import, bulk changes with preview.

**Per engine (adapter):** catalog queries (`pg_catalog`, `information_schema`, `sqlite_master`, `PRAGMA`), types, `EXPLAIN` format and its visual tree, session read-only mechanism, cancel mechanism, locks and sessions (the Operations tab is PostgreSQL's today), views editable through the base table (`viewkeys.rs` relies on `pg_rewrite`), array and JSON editors, server-specific DDL.

**Common to everything:** profiles, credential store, SSH tunnel, TLS settings, start screen, command palette, themes, language, production marking and the write window (10 minutes, typed confirmation), history policy, command-line of the interface.

## 4. Connection categories in the interface

The "New connection" dialog (and the start screen buttons) asks for a **category** first, then the **engine** inside it (a subcategory, in the user's words), then shows that engine's form:

| Category | Engines (first release) | Later |
|---|---|---|
| Relational | PostgreSQL, SQLite | MySQL / MariaDB, then SQL Server |
| Document | MongoDB | |
| Key-value | Redis | |
| Graph and other specialised kinds | | very far ahead; each would be a new family contract |

The sidebar groups saved connections **by category, and inside it by engine** (today it groups by engine, with a folder per engine and a saved order; that order and the collapsed state are kept per level).

**Cloud is a way of connecting, not a category.** It is a field of the profile (connection method) that adds what modern clients offer on top of an existing engine: direct host and port (the default), connection string, SSH tunnel, `srv` discovery (Atlas), and provider authentication (IAM token for RDS, Azure AD, Supabase and Neon poolers). The new-connection dialog shows the method after the engine, so cloud services are easy to find without being a different kind of engine.

Registry in the interface (one entry per engine) replaces the `engine === "mongodb"` branches:

```ts
interface EngineSpec {
  id: EngineId;                 // "postgres" | "sqlite" | "mysql" | "mongodb"
  category: "relational" | "document" | "keyvalue";
  label: string;
  defaultPort: number | null;   // null for file engines
  capabilities: Capability[];
  Form: React.ComponentType<…>; // connection form
}
```

Screens (`TableTab`, `SqlTab`, `DiagramTab`…) receive the capabilities of their connection and hide what is not supported.

## 5. Order of work

Each step ends with the app working and the tests green, in small commits.

1. ✅ **Capabilities and categories, no behaviour change** (done 2026-11-29: `src-tauri/src/engines.rs` holds the categories and the capability list and serves them through `engine_catalog`; `src/engines.ts` is the interface registry; the new-connection dialog asks category then engine; the sidebar groups by category then engine). Capabilities are only consumed where a screen has to hide something: today the SSH tunnel section. `EngineSpec` registry and a capability list for PostgreSQL and MongoDB; the new-connection flow asks for the category and then the engine; the sidebar groups by category and engine; replace the engine branches in `App`, `Sidebar`, `ConnectionDialog` and `StartScreen` with registry lookups. Nothing moves in the backend.
2. ✅ **One session map** (done 2026-11-29: `src-tauri/src/sessions.rs`; a single `Sessions` map of `Arc<dyn Engine>` keyed by the saved connection; `PostgresServer` keeps one sub-session per database and `MongoSession` is one client; command names and session keys are unchanged; the `Engine` trait only says "can be recovered with its concrete type" until a screen needs more). Replace `Sessions(…, …)` by a single map of `Arc<dyn Engine>`, keyed by the saved connection (each adapter manages its own sub-sessions: PostgreSQL one per database, Mongo one client, SQLite one file); keep the command names, change only how they find the session.
3. ✅ **Relational contract extracted from PostgreSQL** (done 2026-11-29: `relational.rs` holds `Dialect` (identifier and literal quoting), `RelationalEngine` and the separate `Operations` trait; `postgres.rs` is the PostgreSQL adapter, implemented on the per-database `Session` and only delegating to the existing code, so the rule was *move, do not rewrite*. **Behind the contract now:** catalog reads, table structure and DDL, foreign keys, table pages and counts, running SQL and the ROLLBACK dry run, exporting a table or a query, previewing and applying row changes, importing rows, dropping objects, the ER diagram, the design review, comparing two schemas or two tables (only between sessions of the same engine; the adapter refuses otherwise), cancelling, and the read-only mode. Server operations are a capability trait of their own, because not every relational engine has a server. The production confirmation stays in the common layer (`is_production`, `database_name`); the adapter only says how it applies the mode. **Left outside on purpose:** creating and dropping *databases* and the temporary session of `search_database_relations`, because they work from the saved profile and not from an open session; they become server administration when a second relational engine needs them. **Known debts for step 4:** `ChangeSet`/`ApplyResult` and the result types of `er`, `review`, `schema_diff` and `tablecmp` still live in their PostgreSQL modules and should move to neutral types; the modules behind `compare_schema`, `er_graph` and `design_review` still read `pg_catalog` directly, so SQLite will need its own implementations or a capability flag.) Original plan:
4. ✅ **SQLite as the proof** (done 2026-11-30: `sqlite.rs` implements `RelationalEngine` over `rusqlite` with the SQLite engine bundled in the binary, so nothing has to be installed; one session per saved connection, a profile with a file path and no host, user, TLS or tunnel). **What the proof changed in the contract:** `Dialect` grew from two methods to six (text match, parameter binding, display of values and the null-safe equality used for concurrency checks) so filters and row-change planning (`db::build_where_for`, `edit::plan_for`) are written once for both engines; PostgreSQL's SQL did not change. A new capability, `database_admin`, hides creating and dropping databases, and the menus, palette and SQL editor now **hide what the engine cannot do** (`operations`, `schema_tools`, `explain`) instead of failing. **Still PostgreSQL-only, and hidden for SQLite:** the ER diagram, design review, schema and table comparison (they read `pg_catalog`), `EXPLAIN` and the operations tab. The debts of step 3 (neutral `ChangeSet`/`er`/`review` types) are still open. Original plan: no server and no network, so it is easy to test, and it forces us to find what was PostgreSQL-only. Expected differences: no schemas (one `main`), few types, `PRAGMA` for metadata, no per-session read-only (open the file read-only), no cancel by token (interrupt handle), different `EXPLAIN`.
5. **Document contract** from MongoDB, once step 3 has shown how a family contract feels in practice.
6. ✅ **Redis (key-value family)** (2026-11-30 and 2026-12-01: connection with ACL user, TLS, mutual TLS and SSH tunnel; key browser with `SCAN` and a folder tree; a viewer and editor for every type including streams with consumer groups; create, rename, duplicate, JSON, hexadecimal and bit views, keys that are not UTF-8; bulk delete by pattern with a preview; expiry countdown and auto refresh; a command console with autocomplete, inline help and a read allow-list; a server panel (summary, clients, slow log, key sampling, RediSearch); Pub/Sub; export and import as JSON; HyperLogLog, geo, RedisJSON, TimeSeries and probabilistic types; and an engine gallery on the start screen. **Not done:** Redis Cluster and Sentinel (optional, they need a multi-node test bench), and a test against the real Windows `ssh-agent`.) The third family and the test of the "one contract per family" idea: see the notes below.
7. **MySQL / MariaDB.** The first *network* relational engine after PostgreSQL; checks that the dialect and catalog split holds up.
8. **SQL Server.**
9. **Connection methods for the cloud** (Atlas `srv`, RDS IAM, Azure AD, poolers) as fields of the profile on top of the existing engines.

**Redis notes.**
- Its own screens, nothing shared with the other families: a key browser, a viewer/editor per value type (string, hash, list, set, sorted set, stream), TTL, and a command console. Roughly the size of Mongo phases M0 to M2.
- Keys are browsed with `SCAN` in pages, never `KEYS`, so a huge keyspace does not block the server. The type and TTL come from `TYPE` and `TTL`/`PTTL`; the value size from `MEMORY USAGE` where allowed.
- "Databases" are the numbered logical databases (`0` to `15` by default), and Redis Cluster has only `0`.
- Safety follows the same rules: read-only by default, the 10-minute write window, typed confirmation in production. Like Mongo, Redis has **no per-session read-only**, so the app only offers read commands in read-only mode (a command allow-list, rejecting `FLUSHALL`, `FLUSHDB`, `CONFIG`, `DEBUG`, `SHUTDOWN`, `KEYS` on the console, scripts `EVAL`/`FUNCTION`), and the real barrier is an ACL user restricted to read commands (`+@read`).
- TLS, ACL users and the SSH tunnel apply as they do elsewhere. **With an SSH tunnel the TLS certificate is not verified** (the app connects to a local port, so the name cannot match): the tunnel already encrypts and authenticates the path, and the dialog says so. Mutual TLS takes the client certificate and key as PEM file paths in the profile (never the content).
- **Destructive operations have their own limits** (decided 2026-12-01): bulk delete only with `UNLINK`, a mandatory preview, at most 10 000 keys per confirmation, a pattern with at least one fixed character, and in production the pattern and the count typed (`user:* 120`); import in production asks for `importar N`; `CLIENT KILL` only with writing enabled and never against this app; Pub/Sub and its publish use a separate connection, and publishing needs writing enabled. `MONITOR`, `CONFIG`, `FLUSH*`, scripts and blocking commands stay blocked in the console. The console history is **not** saved to disk (a command may carry a secret).
- Module types (RedisJSON, TimeSeries, Bloom/Cuckoo/Count-Min/Top-K/t-digest) and RediSearch need Redis Stack on the server; without it those types never appear. Module reads are in the console allow-list; their writes are not.
- Caveat: a third family for one engine costs a contract, a form, a tree and several viewers. It is worth it because it is requested, but it is the point where the "family" idea is least reused; if a second key-value engine never arrives, the family layer for it can stay thin.

## 6. Risks

- **Abstracting too early.** With one relational engine any contract is a guess. Mitigation: step 4 (SQLite) comes right after the extraction and is allowed to change the contract.
- **A big refactor over working code.** There are 319 interface tests and 124 backend tests (plus integration tests against real servers) that must stay green at every step. Mitigation: small commits, move before rewrite, no behaviour changes in the same commit as a move.
- **Capabilities that grow without end.** A capability per feature is easy to over-do. Rule: add one only when a screen actually has to hide something because of it.
- **Duplicated logic hiding in the adapter.** If two adapters contain the same code, it belongs in the family layer. Review for this at the end of each engine.
- **Different safety models.** PostgreSQL has a per-session read-only; MongoDB has none and relies on the role; SQLite can open a file read-only; MySQL has `SET SESSION TRANSACTION READ ONLY`. The write window and the production confirmation stay in the **common** layer and the adapter only says how it enforces read-only (`read_only_session` capability, or "guardrail only").
- **Binary size and build time.** Each driver adds weight (MongoDB added 2.2 MB and a 16-minute release build). Measure after each engine, as was done for Mongo.
- **Specialised engines far ahead (graph and others).** They do not fit the relational, document or key-value contracts. The design allows it by adding a new family contract and category without touching the others; nothing is built for them now.
- **Tests that need servers.** SQLite needs none. MySQL needs a disposable server like the PostgreSQL and `mongod` ones, under the same rule: never write to a database without permission in that session.

## 7. Decisions (2026-11-28)

1. **Cloud is a way of connecting, not a category.** It is a connection method of the profile, as modern clients do it (see section 4).
2. **Session key:** one session per saved connection; each adapter manages its own sub-sessions.
3. **Relational engines after SQLite:** MySQL / MariaDB first, then SQL Server. Graph and other specialised databases are for the far future.
4. **Redis is worth doing now,** as the key-value category (the main caveat is the cost of a third family for one engine, noted in section 5).
5. **Sidebar:** grouped by category, and inside it by engine (the subcategory).

6. **Schema comparison works within the same engine only** (decided by the assistant, accepted by the user, 2026-11-28). Reasons: the comparison writes a DDL script for the target, and DDL, types, defaults, identity columns and constraints differ per engine; translating them is a migration tool, not a comparison, and a wrong translation would be worse than none. The diff engine and the script writer sit in the relational family layer and take a dialect, so PostgreSQL to PostgreSQL, MySQL to MySQL and so on all reuse them. Comparing **data** (two tables, two pinned results) is not affected and can cross engines, since it compares values as text.
7. **Capabilities live in Rust as the single source of truth** and are sent to the interface on connect; the interface registry only holds what is purely visual (label, icon, form).

Nothing is left open: step 1 can start.

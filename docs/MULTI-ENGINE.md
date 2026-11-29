# Design: several database engines

Status: **proposal, not implemented** (written 2026-11-28; work starts 2026-11-29). It fixes the problem, the architecture, what is shared and what is not, the order of work and the risks. Open questions are at the end: they should be answered before the first commit.

Goal: Hyrax Studio accepts more engines (relational first, then document, key-value and cloud variants) by adding **a connection category** to the "New connection" flow and **an adapter per engine**, without copying logic that two engines really share. Cloud databases come after this, as variants of engines that already exist.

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
  └ relational: grid, ER, …      └ DocumentEngine      (family contract)
  └ document: viewer, schema…         └ mongodb adapter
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

The "New connection" dialog (and the start screen buttons) asks for a **category** first, then the **engine**, then shows that engine's form:

| Category | Engines (first release) | Later |
|---|---|---|
| Relational | PostgreSQL, SQLite | MySQL / MariaDB, SQL Server |
| Document | MongoDB | |
| Key-value | | Redis |
| Cloud | | Atlas (`mongodb+srv`), RDS / Cloud SQL / Azure / Supabase / Neon (PostgreSQL with their own authentication) |

The sidebar groups saved connections by category (today it groups by engine, with a folder per engine and a saved order). **Cloud is not a category of engines but a way of connecting**: it adds authentication variants (IAM token, Azure AD) and `srv` discovery to an existing engine, so it is better modelled as an *auth/connection method* of the profile than as a separate adapter. To decide (see open questions).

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

1. **Capabilities and categories, no behaviour change.** `EngineSpec` registry and a capability list for PostgreSQL and MongoDB; the new-connection flow asks for the category; replace the engine branches in `App`, `Sidebar`, `ConnectionDialog` and `StartScreen` with registry lookups. Nothing moves in the backend.
2. **One session map.** Replace `Sessions(…, …)` by a single map of `Arc<dyn Engine>`; keep the command names, change only how they find the session. Session keys unified (decide the shape, see open questions).
3. **Relational contract extracted from PostgreSQL.** Define `RelationalEngine` and `Dialect` from what `db.rs`, `schema.rs`, `edit.rs`, `import.rs`, `export.rs`, `er.rs` and `schema_diff.rs` already do; PostgreSQL becomes the first adapter. The moves are mechanical; the rule is **move, do not rewrite**. Anything that cannot be written without `pg_catalog` stays in the adapter and is declared as a capability.
4. **SQLite as the proof.** No server and no network, so it is easy to test, and it forces us to find what was PostgreSQL-only. Expected differences: no schemas (one `main`), few types, `PRAGMA` for metadata, no per-session read-only (open the file read-only), no cancel by token (interrupt handle), different `EXPLAIN`.
5. **Document contract** from MongoDB, once step 3 has shown how a family contract feels in practice.
6. **MySQL / MariaDB.** The first *network* relational engine after PostgreSQL; checks that the dialect and catalog split holds up.
7. **Cloud variants** (Atlas, RDS and similar) as connection methods of existing engines.

## 6. Risks

- **Abstracting too early.** With one relational engine any contract is a guess. Mitigation: step 4 (SQLite) comes right after the extraction and is allowed to change the contract.
- **A big refactor over working code.** There are 319 interface tests and 124 backend tests (plus integration tests against real servers) that must stay green at every step. Mitigation: small commits, move before rewrite, no behaviour changes in the same commit as a move.
- **Capabilities that grow without end.** A capability per feature is easy to over-do. Rule: add one only when a screen actually has to hide something because of it.
- **Duplicated logic hiding in the adapter.** If two adapters contain the same code, it belongs in the family layer. Review for this at the end of each engine.
- **Different safety models.** PostgreSQL has a per-session read-only; MongoDB has none and relies on the role; SQLite can open a file read-only; MySQL has `SET SESSION TRANSACTION READ ONLY`. The write window and the production confirmation stay in the **common** layer and the adapter only says how it enforces read-only (`read_only_session` capability, or "guardrail only").
- **Binary size and build time.** Each driver adds weight (MongoDB added 2.2 MB and a 16-minute release build). Measure after each engine, as was done for Mongo.
- **Tests that need servers.** SQLite needs none. MySQL needs a disposable server like the PostgreSQL and `mongod` ones, under the same rule: never write to a database without permission in that session.

## 7. Open questions

1. **Cloud as a category or as a connection method?** Proposal: a method (auth and discovery variants of an engine), listed under its own heading in the new-connection dialog so people find it.
2. **Session key.** PostgreSQL uses `profile::database` (one session per database, because a connection is bound to one database); MongoDB uses the profile id. SQLite is one file. Should the common layer key sessions by profile and let each adapter manage its own sub-sessions?
3. **Which relational engine after SQLite:** MySQL/MariaDB (most requested) or SQL Server?
4. **Is Redis worth a key-value family** now, or only when someone needs it? It would add a third family contract for one engine.
5. **Sidebar:** group by category, by engine inside each category, or let the user choose (folders with a saved order, as it works today)?
6. **Schema comparison across engines** (PostgreSQL → MySQL)? Probably not: compare within the same engine only.
7. **Where do the capabilities live:** declared in Rust and sent to the interface on connect (one source of truth), or duplicated in the interface registry? Proposal: Rust is the source of truth.

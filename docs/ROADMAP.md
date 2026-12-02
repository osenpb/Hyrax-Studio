# Roadmap

Product goal: a database client with DataGrip's essential features but lightweight (small binary, instant startup, low memory) thanks to Rust and Tauri. Priority goes to what is used every day and to what prevents accidents in production.

Status: ✅ done · 🟡 partial · ⬜ pending

## Done

| Stage | Contents |
|---|---|
| 0 Foundations | Project structure, Tauri 2 + React, documentation |
| 1 Connection and metadata | Connection with and without TLS, schemas, tables, columns, primary keys |
| 2 Navigator | Server → databases → schemas → objects → columns tree, lazy loading, filter |
| 3 Table viewer | Pagination, sorting, counts, structure, cell inspector |
| 4 SQL editor | Multiple statements, results in tabs, detailed errors |
| 5 Connections | Saved, with the password in the system credential store |
| 5b Robustness | Read-only mode, cancel, time limit, streamed results with a cap |
| 6 Editor | CodeMirror, table and column autocomplete, history, formatting, Explain/Analyze |
| 7 Data | Per-column filters, multi-column sorting, export CSV/JSON/INSERT, copy rows, formatted JSON |
| 8 Editing | Cells, new and deleted rows as pending changes, SQL review, atomic apply with concurrency control |
| Security | Production marking, server-side confirmation, verified TLS, CSP, dangerous statements, dry run with ROLLBACK. See `SECURITY-REVIEW.md` |
| 9 Schema navigation | Ctrl+N (tables, views, materialized views, foreign tables, functions, procedures, sequences) and the Ctrl+Shift+A command palette; DDL for tables, views, functions and sequences; foreign keys navigable both ways; full Structure tab (columns, FKs, references, indexes, constraints, triggers, statistics and size) |
| 10 SQL console | Ctrl+Enter runs the statement at the cursor and Ctrl+Shift+Enter the whole script; `:name` parameters; autocomplete of aliases, JOIN suggested from FKs, functions with their signature and 17 snippets; open and save `.sql` scripts; find and replace; execution plan as a tree with the most expensive node highlighted; pinned results to compare |
| 11 Advanced data | Import CSV/TSV/JSON with column mapping, preview, ROLLBACK dry run and a single transaction; compare two pinned results; row view as a form with JSON editor, arrays and long text; editing with active filters; virtualized grid |

## Stages 9 to 11: items that were pending (all done 2026-11-28)

- ✅ **Editing through updatable views.** A view that PostgreSQL treats as automatically updatable (one base table, no grouping or joins) and that shows every primary key column of that table can be edited like a table: the key columns of the view identify each row, with the same per-row concurrency control. The view column ↔ base column map comes from the normalized view definition. Views with joins, grouping, `DISTINCT`, over other views, materialized, or that hide the key stay read-only, with a message that says why. Computed columns are refused by PostgreSQL and nothing is applied.
- ✅ **Context-aware keywords** in autocomplete: the clause under the cursor (start of statement, `SELECT` list, `FROM`/`JOIN`, `WHERE`/`ON`/`HAVING`, `GROUP BY`, `ORDER BY`, `LIMIT`, `INSERT`, `UPDATE`, `DELETE`, `CREATE`/`ALTER`/`DROP`, subqueries included) ranks the keywords that make sense there first; the others appear only after two typed letters or with Ctrl+Space.
- ✅ **Saved scripts and snippets**: a **Scripts** button in the SQL editor opens a dialog with a scripts folder chosen with the native dialog (list, search, load, save here with overwrite confirmation, delete). Only plain file names inside that folder are read or written. There is also a tab for **your own snippets** (abbreviation, description, template with `${field}` placeholders) that expand like the built-in ones and override a built-in with the same abbreviation.
- ✅ **Comparing two tables, in full**: *Compare with another table…* in the table menu. Both tables are read whole through cursors, ordered by the key text with the `C` collation (the same on every server), and merged row by row, so only a batch of each side is in memory: it works with millions of rows, in one connection or across two. It reports added, removed and changed rows (totals count everything; up to 2,000 differences are listed), columns that are not compared and repeated keys. Values are compared as text. It only reads, in a read-only transaction; cancel is available. Comparing two pinned results (up to 5,000 rows) is still there.
- ✅ **Go to object** now also lists indexes, constraints (check and foreign key; primary and unique keys are covered by their index), triggers, enums, composite and range types and domains, each opening its DDL (2026-11-16).

## Next

### Stage 12 — Diagrams and schema comparison (✅ done 2026-11-16)
- ✅ ER diagram (2026-11-16): a schema or a table and its neighbours (1 to 3 foreign key hops), opened from the schema or table menu or the palette. Tidy from the first frame: layered automatic layout (referenced tables to the left) with long relationships routed through the gaps between tables, crossing minimisation, related groups packed side by side and unrelated tables in a grid below; **Rearrange** returns to it after dragging. Reading direction **Automatic** (picks horizontal or vertical, whichever fits the window better), horizontal or vertical; columns as **Keys**, **All** or **Names only**; **Group** tables into architectural domain boxes **by name prefix** (`user_*`, `order_*`) or **by relationships** (automatic communities, named after their most referenced table, with heavily referenced tables set apart in a *Core* box); relationships between domains are drawn faint until highlighted. From a table's diagram the central table can be changed, or the whole schema shown, without leaving the tab. Crow's foot notation with optional and one-to-one relationships, key columns or all columns, zoom, minimap, table search, drag, highlight of a table's relationships (also on hover), open data or DDL from the diagram, up to 150 tables, and **Copy Mermaid** (`erDiagram` text). Views and materialized views are not drawn. The diagram can be saved as **SVG** or **PNG** (full detail whatever the zoom), and the tables you move by hand are remembered per connection, schema and diagram shape (columns, direction, grouping); **Rearrange** forgets them. Laying out the maximum of 150 tables takes milliseconds.
- ✅ Design review (2026-11-16): a tab per schema or per database (schema and database menus, or the palette) with 15 read-only rules: tables without a primary key, foreign keys without an index or with a different type from the column they reference, duplicate and redundant indexes, unused indexes (never those that back a key or a foreign key), `money`, binary floats in amount-like columns, `timetz`, `timestamp` without time zone, `char(n)`, `json`, possibly missing foreign keys (heuristic on `_id` columns) and names that need quotes. Each rule explains why it matters; most come with a suggested SQL fix that can be copied or opened in the SQL editor, never run by Hyrax.
- ✅ Schema comparison (2026-11-16): any two schemas, in the same database or in two connections (schema menu → **Compare with another schema…**, or the palette). Compares tables, columns (type, null, default, identity), constraints, indexes, triggers, views, functions and procedures, enums, composite, domain and range types, standalone sequences and comments. It lists the changes grouped by table, each one selectable (destructive ones start unchecked), and writes the script for the target in dependency order (types, functions, sequences, tables, then constraints, indexes, views and triggers; drops last), inside a transaction, with the target `search_path`. The script is shown, copied or opened in the SQL editor of the target connection; Hyrax never runs it. Warnings explain what may fail (a NOT NULL column with no default, a type change, a view or function whose shape changes). Not compared: permissions, partitions, foreign tables, column order, extensions, policies and rules; things that cannot be altered (enum value removal, generated columns, collation) are listed as "review by hand".

### Stage 13 — Operations (✅ done 2026-11-16)
- ✅ Operations tab (connection or database menu, or the command palette) with read-only views: sessions, blocking, locks, tables, indexes, databases, roles, privileges, extensions and available extensions. Sessions, blocking and locks refresh on their own if asked. Cancel a query or terminate a session from the grid, with typed confirmation in production; Hyrax's own session is refused.
- Bloat is estimated from dead tuples (`dead_pct`); exact bloat would need `pgstattuple`. Installing extensions and changing roles are not done (the tab only reads).

### Stage 14 — Connection and distribution
- ✅ SSH tunnel (private key or password, server host key pinned to the connection) and `postgresql://…` connection strings.
- ✅ Import connections from DBeaver (`data-sources.json`) and pgAdmin (`servers.json`) with a preview; passwords are never read, so each imported connection gets its password afterwards.
- ✅ SSH tunnel through the system SSH agent (OpenSSH `ssh-agent` pipe or Pageant) and through up to 3 jump hosts, each with its own pinned host key and credentials.
- 🟡 Installer (built unsigned); ⬜ code signing and automatic updates.
- Security review before every release.

### Stage 15 — Security audit of the whole application (🟡 partial, requested 2026-11-28)

A first pass was done on 2026-12-02 (code review of the AI access and recent features, dependencies, SSH tunnel tests): see the findings in [SECURITY-REVIEW.md](SECURITY-REVIEW.md). The AI check fixes were verified against disposable PostgreSQL and MongoDB servers. Pending: fuzzing, hostile servers of each engine, Redis and TLS integration tests and the end-to-end run.

A full audit, not the per-release review of stage 14. It should run **after the multi-engine work** (`MULTI-ENGINE.md`) so it covers the final architecture, and before any public release. The last review (`SECURITY-REVIEW.md`, 2026-11-10, updated 2026-11-11 and 2026-11-28) covered PostgreSQL, the SSH tunnel and the new MongoDB writing; it did not cover what comes next.

Scope to cover:
- **Every engine's adapter:** query construction and injection (SQL, MongoDB filters and pipelines, Redis commands and the allow-list), identifier quoting per dialect, read-only guardrails and the write window, production confirmation enforced in the backend.
- **Data crossing into the webview:** rendering of untrusted values (cell values, document fields, key names, error text), the Content Security Policy, Tauri capabilities and permissions, every `#[tauri::command]` (who can call it, with what, what it writes), file access (only through the native dialogs and the scripts folder).
- **Secrets:** credential store use, nothing sensitive in `profiles.json`, logs, history, exports, scripts, snippets or the clipboard; behaviour of "erase saved data"; the connection methods for the cloud (tokens, IAM, Azure AD) when they exist.
- **Network:** TLS modes and certificate validation per engine (native-tls, rustls), SSH tunnel host-key pinning, `ssh-agent` and jump hosts if built, connection strings with credentials.
- **Dependencies and supply chain:** `cargo audit` and `npm audit` (open notices: `russh`, `crypto-bigint`, `rsa`, `cookie`, `url`), `cargo deny` or equivalent for licences and sources, lock files, a check of what each new driver pulls in.
- **Distribution:** code signing, update channel integrity and rollback once automatic updates exist, installer permissions, what the app writes to disk and where.
- **Method:** code reading by area, dynamic tests against disposable servers of each engine (hostile inputs, injection attempts, oversized data, malformed documents), fuzzing of the parsers (the mongosh-style shell, CSV/JSON import, connection strings, view definitions), and an end-to-end run of the real application through the WebView2 debugger. Findings go into a new dated section of `SECURITY-REVIEW.md` with severity and status, and fixes ship as small commits with a regression test each.

## Several engines (in progress)

Design and the nine steps are in [MULTI-ENGINE.md](MULTI-ENGINE.md).

- ✅ **Step 1 (2026-11-29):** engine categories and capabilities (Rust is the single source, sent to the interface through `engine_catalog`), an interface registry, a category step in the new-connection dialog and a sidebar grouped by category and then by engine. No behaviour change in the backend.
- ✅ **Step 2 (2026-11-29):** one session map (`sessions.rs`) instead of one per engine; no change in commands or keys.
- ✅ **Step 3 (2026-11-29):** the relational contract (`relational.rs`, `postgres.rs`) covers every session command of PostgreSQL: catalog, data, SQL, export, editing, import, comparisons, ER, review, structure and DDL, cancel and read-only mode; operations are a capability trait. Creating and dropping databases still work from the saved profile.
- ✅ Step 4: SQLite (bundled engine, file connections, real read-only through `PRAGMA query_only`, cancel and time limit, row editing, import and export). The tools that read `pg_catalog` are hidden for it.
- ✅ Step 6: Redis (stages R1 to R5, 2026-11-30 to 2026-12-01): everything in `docs/MULTI-ENGINE.md` except Cluster and Sentinel (optional, not started).
- ⬜ Steps 5, 7, 8 and 9: the document contract, MySQL/MariaDB, SQL Server and cloud connection methods.

## Ideas backlog (noted 2026-12-02)

Proposed, not scheduled. Effort is a rough estimate.

**Everyday use**

| Status | Idea | What it solves | Effort |
|---|---|---|---|
| ✅ | Session restore (2026-12-02) | Table and SQL editor tabs come back after reopening, without connecting until asked. SQL text is kept only while query history is enabled; filtered tabs and other kinds of tab are not restored | Medium |
| ✅ | A sidebar filter that searches the whole open database (2026-12-02) | Shows only the schemas with matches; filters the collections of open MongoDB databases too; never connects to a closed one | Low |
| ✅ | Favourites and recent tables (2026-12-02) | Pin what is used all the time. Tables and views of PostgreSQL and SQLite only | Low |
| ✅ | Excess permissions warning (2026-12-02) | When giving AI access to PostgreSQL and when marking a PostgreSQL connection as production | Low |
| ⏸ | Backup and restore | `pg_dump` / `pg_restore` from the interface, with extra protection on production. Not for now (decided 2026-12-02) | Medium |
| ✅ | Quick charts (2026-12-02) | Bars (first 50 rows) or a line (first 500) from a SQL result. See the possible improvements below | Medium |
| 🟡 | pgvector support | Done: long vectors are summarised in the grid, with the whole value in the cell inspector. Pending: hide extension functions from the explorer; emit `CREATE EXTENSION` in schema comparison; help with HNSW and IVFFlat indexes. Not yet tested against pgvector | Low for the grid, more for the rest |

**AI access**

| Status | Idea | What it solves |
|---|---|---|
| ⏸ | The assistant proposes, you run (later, not a priority) | A tool that only leaves the SQL written in a Hyrax editor for review; it runs nothing |
| ✅ | Finer grants (2026-12-02) | Done as the SQL of a read-only database user limited to some schemas, so the database enforces it. Per table: edit that SQL by hand |
| ⏸ | Per-query approval on production (later) | Optionally see each query of the assistant before it runs |
| ⬜ | Configurable masking | Add your own sensitive names per connection (already planned in `MCP.md`) |

### Charts: possible improvements

Today: bars or a line, one series, drawn in SVG without libraries from the rows already loaded in a SQL result.

**What other clients offer** (from their documentation, searched 2026-12-02; check before relying on it):

| Client | Charts |
|---|---|
| [DataGrip](https://www.jetbrains.com/help/datagrip/2025.2/tables-view-data.html) | Bar, pie, area, line, scatter, bubble, stock, area range and histogram; several series, grouping, export to PNG |
| [DBeaver](https://dbeaver.com/docs/dbeaver/Managing-Charts) | Bar, line and pie, with aggregations and a row limit; not listed for the Community edition |
| [pgAdmin 4](https://www.pgadmin.org/docs/pgadmin4/latest/query_tool.html) | Line, stacked line, bar, stacked bar and pie; zoom and download |
| [TablePlus](https://tableplus.com/docs/gui-tools/metrics-board) | Bar, line and pie, and a dashboard (Metrics Board) to pin charts fed by queries |
| Beekeeper Studio | No chart documentation found; it has a plugin system |

**Without external libraries** (keeps the app small, more code of our own)

| Improvement | Effort |
|---|---|
| Copy or save the chart as PNG or SVG | Low |
| Charts in table tabs, pinned results and MongoDB aggregations | Low |
| Group and aggregate the loaded rows (sum, count, average), saying that it covers only those rows | Medium |
| Sort by value; place dates on a real time axis | Medium |
| Several series (grouped or stacked bars, several lines) with a legend | Medium |
| Histogram of a numeric column; scatter plot | Medium |
| A board of saved charts that run again on request, like TablePlus | High |

**With an external library** (sizes are compressed, measured by [a competitor of these libraries](https://tanstack.com/charts/latest/docs/comparison): take them as indicative)

| Library | Size | License | Good for |
|---|---|---|---|
| uPlot | about 22 kB | MIT | Time series with many points, zoom |
| Chart.js | about 45 to 60 kB | MIT | The common types with little code |
| Observable Plot | about 85 to 95 kB | Permissive (check) | Exploring data: histograms, facets |
| Apache ECharts | about 155 to 175 kB | Apache-2.0 | The widest set of types and interaction |

**Recommendation:** stay without a library for export, grouping and a time axis. If zoom or thousands of points are needed, add uPlot; ECharts only if a dashboard with many chart types is wanted.

Before giving the app to other people, stage 14 still needs a signed installer and automatic updates.

## Interface language

- ✅ English (default) and Spanish, switchable in Settings and applied instantly; backend errors translated; regression tests for both languages.
- ⬜ Other languages: add a dictionary next to `src/i18n/en.ts` and the template list in `src/i18n/backend.ts`.
- ⬜ Text that comes from the database or the driver (server errors, PostgreSQL messages) is shown as the server sends it.

## MongoDB (in progress)

- ✅ **M0 (2026-11-11):** `engine` field, start screen, one connection form per engine, MongoDB connection test with the official driver.
- ✅ **M1 (2026-11-11):** read-only exploration: databases, collections, documents with quick filter, sort, fields and paging, counts and a BSON-aware document viewer. ✅ M2 (query and analysis) and M3 (safe writing, 2026-11-28) are done; M4 (advanced connection) is partly done, see [MONGODB.md](MONGODB.md).
- **MongoDB support**, with a start screen to choose the engine. It was decided (2026-11-11) to build it in parallel with stages 12 to 14. Scope, decisions, phases (M0 to M4) and risks are in [MONGODB.md](MONGODB.md). The security rules stay: read-only by default, production marked with confirmation and credentials in the system store; in Mongo, read-only is a weaker guardrail (there is no per-session equivalent) and the real barrier is a user with the `read` role.

## Known limitations
- All values are shown as text (Postgres simple protocol); there are no native types in the grid.
- If a result exceeds 100,000 rows, Hyrax cancels the query on the server and shows "100,000+"; later statements of a script are not run. Up to 5,000 rows per result are kept on screen.
- Import supports up to 200,000 rows per file and 64 MB; the file must be UTF-8.
- `:name` parameters are substituted as escaped text literals (they are not bound protocol parameters); they are not detected inside strings, comments or `$$` blocks.
- Function signatures are shown in autocomplete, but their arguments are not filled in.
- The application's read-only mode is a guardrail, not a security barrier (see `SECURITY-REVIEW.md`).
- Requires PostgreSQL 11 or later for the function catalog (`prokind`) and partition foreign keys.
- Tested on Windows only.

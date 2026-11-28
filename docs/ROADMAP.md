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

## Pending from stages 9 to 11

- 🟡 **Editing through updatable views.** Not done: a view has no primary key, so per-row concurrency control has nothing to rely on. It would need to resolve the base table and which view columns carry its key.
- 🟡 **Context-aware keywords** in autocomplete: today the PostgreSQL dialect keywords are offered without filtering by cursor position.
- 🟡 **Saved scripts**: they are opened and saved as `.sql` files wherever the user chooses (for example, inside a git repository), but there is no panel with a scripts folder. There are no user-defined snippets either.
- 🟡 **Comparing two tables**: the rows that are loaded are compared (a page of the table or the result of `SELECT * FROM …`, up to 5,000 rows), with a warning if the result is truncated. There is no full comparison of huge tables.
- ✅ **Go to object** now also lists indexes, constraints (check and foreign key; primary and unique keys are covered by their index), triggers, enums, composite and range types and domains, each opening its DDL (2026-11-16).

## Next

### Stage 12 — Diagrams and schema comparison (✅ done 2026-11-16)
- ✅ ER diagram (2026-11-16): a schema or a table and its neighbours (1 to 3 foreign key hops), opened from the schema or table menu or the palette. Tidy from the first frame: layered automatic layout (referenced tables to the left) with long relationships routed through the gaps between tables, crossing minimisation, related groups packed side by side and unrelated tables in a grid below; **Rearrange** returns to it after dragging. Reading direction **Automatic** (picks horizontal or vertical, whichever fits the window better), horizontal or vertical; columns as **Keys**, **All** or **Names only**; **Group** tables into architectural domain boxes **by name prefix** (`user_*`, `order_*`) or **by relationships** (automatic communities, named after their most referenced table, with heavily referenced tables set apart in a *Core* box); relationships between domains are drawn faint until highlighted. From a table's diagram the central table can be changed, or the whole schema shown, without leaving the tab. Crow's foot notation with optional and one-to-one relationships, key columns or all columns, zoom, minimap, table search, drag, highlight of a table's relationships (also on hover), open data or DDL from the diagram, up to 150 tables, and **Copy Mermaid** (`erDiagram` text). Views and materialized views are not drawn.
- ✅ Design review (2026-11-16): a tab per schema or per database (schema and database menus, or the palette) with 15 read-only rules: tables without a primary key, foreign keys without an index or with a different type from the column they reference, duplicate and redundant indexes, unused indexes (never those that back a key or a foreign key), `money`, binary floats in amount-like columns, `timetz`, `timestamp` without time zone, `char(n)`, `json`, possibly missing foreign keys (heuristic on `_id` columns) and names that need quotes. Each rule explains why it matters; most come with a suggested SQL fix that can be copied or opened in the SQL editor, never run by Hyrax.
- ✅ Schema comparison (2026-11-16): any two schemas, in the same database or in two connections (schema menu → **Compare with another schema…**, or the palette). Compares tables, columns (type, null, default, identity), constraints, indexes, triggers, views, functions and procedures, enums, composite, domain and range types, standalone sequences and comments. It lists the changes grouped by table, each one selectable (destructive ones start unchecked), and writes the script for the target in dependency order (types, functions, sequences, tables, then constraints, indexes, views and triggers; drops last), inside a transaction, with the target `search_path`. The script is shown, copied or opened in the SQL editor of the target connection; Hyrax never runs it. Warnings explain what may fail (a NOT NULL column with no default, a type change, a view or function whose shape changes). Not compared: permissions, partitions, foreign tables, column order, extensions, policies and rules; things that cannot be altered (enum value removal, generated columns, collation) are listed as "review by hand".

### Stage 13 — Operations (✅ done 2026-11-16)
- ✅ Operations tab (connection or database menu, or the command palette) with read-only views: sessions, blocking, locks, tables, indexes, databases, roles, privileges, extensions and available extensions. Sessions, blocking and locks refresh on their own if asked. Cancel a query or terminate a session from the grid, with typed confirmation in production; Hyrax's own session is refused.
- Bloat is estimated from dead tuples (`dead_pct`); exact bloat would need `pgstattuple`. Installing extensions and changing roles are not done (the tab only reads).

### Stage 14 — Connection and distribution
- ✅ SSH tunnel (private key or password, server host key pinned to the connection) and `postgresql://…` connection strings.
- ⬜ SSH tunnel with `ssh-agent` and jump hosts; import connections from DBeaver and pgAdmin.
- 🟡 Installer (built unsigned); ⬜ code signing and automatic updates.
- Security review before every release.

## Interface language

- ✅ English (default) and Spanish, switchable in Settings and applied instantly; backend errors translated; regression tests for both languages.
- ⬜ Other languages: add a dictionary next to `src/i18n/en.ts` and the template list in `src/i18n/backend.ts`.
- ⬜ Text that comes from the database or the driver (server errors, PostgreSQL messages) is shown as the server sends it.

## MongoDB (in progress)

- ✅ **M0 (2026-11-11):** `engine` field, start screen, one connection form per engine, MongoDB connection test with the official driver.
- ✅ **M1 (2026-11-11):** read-only exploration: databases, collections, documents with quick filter, sort, fields and paging, counts and a BSON-aware document viewer. ⬜ M2 to M4 (query and analysis, safe writing, advanced connection) are pending.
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

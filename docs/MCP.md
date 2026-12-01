# Hyrax MCP: design

Status: stage M0 (design) and M1 (grants, audit and local channel inside the app). The `hyrax-mcp` executable and the database tools come in M2 and later.

## Goal

Let an AI client (Claude Code or any MCP client) query the connections already saved in Hyrax, **production included**, without ever receiving credentials and **without being able to change anything**.

## Components

```
MCP client ──stdio──> hyrax-mcp (no secrets) ──loopback + token──> Hyrax app ──read-only session──> database
```

- **`hyrax-mcp`** (M2): a small executable that speaks MCP over stdio. It never reads `profiles.json` or the credential store. It only forwards requests to Hyrax and returns the answer.
- **Hyrax app**: opens the connections, holds the secrets, applies every rule. If the app is closed the MCP does not answer.
- **Channel**: newline-delimited JSON over a TCP socket bound to `127.0.0.1` on a random port. The socket only exists while at least one grant is active: it opens with the first grant and closes when the last one is revoked or expires. Each time it opens it gets a fresh 256-bit token, written with the port to `mcp-channel.json` in the app config directory (a per-user folder). Every request carries the token; the app compares it in constant time and closes the socket on a mismatch. The file is deleted when the socket closes, and a stale one is removed at startup. Why not a named pipe: loopback plus a token is the same on every platform and the token file is as protected as `profiles.json`.

## Grants

- Off by default for every connection. Held **in memory only**: closing Hyrax revokes everything.
- Per connection: access level (`structure` or `data`), duration (30 min, 1 h or 4 h; nothing else is accepted), and an alias the AI sees instead of the connection name (default: the connection name).
- Production connections need the connection name typed exactly (the same for every engine; it is the name you see in the sidebar).
- Revoking is instant; a request already waiting is checked again when it reaches the front.
- The AI never sees host, port, user, key paths or tunnels. List results carry the alias, the engine, whether it is production, the level and the seconds left.

## Protocol (app side)

One JSON object per line, at most 64 KB. A request:

```json
{ "id": 1, "token": "<hex>", "tool": "list_connections", "args": {} }
```

A response is `{ "id": 1, "ok": <value> }` or `{ "id": 1, "error": "<message>" }`. Errors never carry host, user or paths. M1 tools: `ping` and `list_connections`. M2 adds `list_schemas`, `list_tables`, `describe_table`, `run_query` and `explain`; M3 adds the Redis tools.

Limits the dispatcher applies to every request: 30 requests per minute per connection, answers cut to 256 KB, one request in flight per socket.

## Audit

An append-only JSON lines file, `mcp-audit.log`, in the app config directory: time, connection alias, tool, the query text (never the rows), outcome (`ok`, `denied`, `error`) and the row count. It rotates at 2 MB (one previous file is kept). The app shows the latest entries. Nothing is exported to other tools.

## Rules for the tools (M2 and later)

- Read-only enforced by the database: PostgreSQL `BEGIN READ ONLY` in a session of its own, SQLite `query_only`, Redis read allow-list. The statement scanner is a second layer.
- 200 rows, 10 s and one statement per query. Columns whose names suggest a secret are masked by default (the list is editable per connection).
- On enabling production access Hyrax tries a harmless write inside a rolled-back transaction and warns if the connection user could write.
- No tool writes, deletes or changes structure, in any version.

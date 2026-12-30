# Local mode, MCP server, and HTTP transport

Slice 1.9, issue #12. The `opensnow-mcp` crate holds three things: a
local mode that embeds the same engine with no account, an MCP server
over the engine and catalog, and the HTTP transport for the hosted
control plane. The worksheets UI in slice 1.8, issue #11, builds on
this transport.

## Local mode

`LocalDb::open_with_sizing(dir, cost_cap_units, sizing)` accepts an
optional `WarehouseSizing` for the current session. The default is
64 MiB and one running query.

`LocalDb::open(dir, cost_cap_units)` opens a database under one
directory: a SQLite catalog file and a local warehouse. There is no
account, no credential, and no Postgres. Reopening the directory
reopens the database with its tables intact.

Local mode is not a second engine. It registers the same Iceberg
catalog on an `EngineService` tenant, and every statement runs through
the control plane's SQL guard, the same function the hosted path uses:
table names are qualified to the namespace, statement types are
limited to the same set, and anything the guard cannot qualify is
rejected. The namespace is the fixed name `local`. The test suite runs
the same fixture and the same compatibility queries through local mode
and through the hosted authenticated path and compares the rows.

MERGE, UPDATE, and DELETE use the storage copy-on-write writer in both
modes, under engine admission, cap checks, and cost recording. Reads and
other writes use the engine SQL path. Reads in the same instance see the
committed mutation.

## MCP server

The server speaks JSON-RPC 2.0. It handles `initialize`, `ping`,
`tools/list`, and `tools/call`. Two transports share one handler:

- Stdio, over a local database. This is the default for the
  `opensnow-mcp` binary: one JSON-RPC message per line.
- Streamable HTTP style: `POST /mcp` on the HTTP transport, over the
  hosted control plane, with a Bearer token.

The server offers 26 tools.

| Tool | What it does |
| --- | --- |
| update_sizing | Hosted admin with write scope. Set the workspace size or pass `{"sizing":null}` for defaults. |
| provision_database | Hosted: accepts optional `sizing` and creates a tenant, its first admin, and a first token in one call, and returns the token once. Local: returns the open local database. |
| list_ai_functions | Show the five SQL signatures, provider name, model, limits and enabled flag. |
| get_ai_provider | Read the connection and current UTC month's recorded usage. Any scope. No key material. |
| set_ai_provider | Set up, edit, test or switch AI on and off. Hosted management requires an admin with write scope. |
| delete_ai_provider | Remove the connection and its credential. Hosted management requires an admin with write scope. |
| attach_catalog | Check a shared catalog and save it. Returns namespace and table counts. Hosted calls need write scope. |
| list_attached_catalogs | Show names, addresses, warehouses, sign-in modes, status, expiry and refresh times. Any scope. No secrets. |
| detach_catalog | Remove the catalog named by `name`, its table names and its token. Hosted calls need write scope. |
| list_tables | Native names and full shared names in sorted order. The `external` array identifies shared tables. |
| describe_table | Column names and types for one table. |
| search_schema | Tables and columns whose names contain the query text, case-insensitive. |
| sample_rows | Up to `limit` rows from one table. Default 10, max 100. |
| query | One read-only statement. Write statements are refused. |
| execute_write | One write statement: create, insert, update, delete, merge, drop. Read statements are refused. |
| list_definitions | List shared metrics and terms with name, kind, meaning, status and version. |
| get_definition | Pass `name` to read the full text, ID, parsed fields and certification stamp. |
| set_definition | Pass `definition_text` and optionally `id` to create or edit. Every save requires write scope and produces a draft. |
| certify_definition | Pass `name` and `status` (`governed` or `draft`). Hosted certification changes require write scope and the admin role. |
| get_chart_spec | Read a worksheet's Vega-Lite v5 spec. |
| set_chart_spec | Save or clear a worksheet chart. Hosted calls require write scope. |
| list_dashboards | List the caller's dashboards. |
| get_dashboard | Read a dashboard with its ordered tiles and latest results. |
| cost_records | The caller's query log from slice 1.7, with the cost of each query in dollars. |
| cost_summary | The caller's cost totals. |
| docs_search | Lines from the shipped docs that match the query text. |

Query results carry the metered outcome from slice 1.7: rows returned,
vCPU-seconds, elapsed time, the cost record sequence, and the cost in
dollars at the internal rate in docs/COST-MODEL.md. That rate is our
internal cost, not a customer price.

### Connect AI functions

Start with `list_ai_functions`. The provider and model are null until an
admin connects one. For a model running on the opensnow machine, pass
a form like this to `set_ai_provider`, substituting the installed model.

```json
{"name":"Support","base_url":"http://localhost:11434/v1","model":"ticket-summary","monthly_token_cap":500000,"test_only":true}
```

The test sends one word and asks for one token. It saves nothing.
Omit `test_only` to save. Add `credential` for a provider that requires a
bearer key. A blank key keeps the saved key when editing. To change the
endpoint, supply a new key or delete and reconnect without one. Send
`{"enabled":true}` to enable the connection or false to disable it. Set
`monthly_token_cap` to null to remove the cap. Local mode has one admin
and needs no opensnow account.

Review [what leaves and the five-row sample](help/turn-on-ai-functions.md).
A final LIMIT alone does not bound provider calls. Filter, sort and limit
inside a subquery and call AI in the outer SELECT. Use AI expressions in
SELECT and WHERE. For grouping, sorting, joins and aggregates, compute
the AI column in a subquery first. No nested AI calls or AI inside
UPDATE, DELETE or MERGE. These rules also apply at pgwire Parse.
At Execute the connection and current cap are checked again.

The fixed system instructions for the four shaped functions follow.
The text input is the user message. The second argument, where present,
follows the last space in the instruction. `ai_complete` sends only the
prompt as a user message and requests up to 1,024 output tokens.

- `ai_summarize` (512 tokens) uses “Summarize the text briefly. Return only the summary.”
- `ai_sentiment` (16 tokens) uses “Rate the sentiment of the text from -1 (negative) to 1 (positive). Return only one number.”
- `ai_classify` (16 tokens) uses “Classify the text. Return exactly one of these comma-separated categories: ” followed by the category list.
- `ai_extract` (512 tokens) uses “Answer the following question using only the text. Return only the answer. Question: ” followed by the question.

### Read a shared catalog

Pass `name`, `url`, `warehouse` and `secret` to `attach_catalog`.
The default `auth_mode` is `credential`. It exchanges the secret for a token
with `scope` set to `session:role:external` unless you supply another scope.
Use `token` for a ready-made bearer token. You can include `expires_at`
for display. A failed check saves nothing. Use HTTPS for an external
catalog. The provider must issue temporary keys for the files.
See [Storage](STORAGE.md#shared-catalogs) for supported locations.

Use `list_tables` and `search_schema` to find shared tables.
Pass a name such as `acme_share.db.events` to `describe_table` or
`sample_rows`. Detail includes `source_catalog` and `current_snapshot`
as text to keep the exact ID. A missing snapshot gives null.
Use the full name in `query`. Each statement reads the current snapshot.
Nested namespaces appear in discovery only. To make a local copy, use `execute_write`
with `INSERT INTO events SELECT * FROM acme_share.db.events`.

The HTTP equivalents use the same Bearer token. Send the create fields to
`POST /api/attaches`. Read the `attaches` array with `GET /api/attaches`.
Send `{"name":"acme_share"}` to `POST /api/attaches/refresh` to refresh
the listing or `POST /api/attaches/delete` to disconnect. All three POST
routes need write scope. If the provider rejects the token, the status
changes to `access failed`. Detach and attach again with a new token.

### Use a shared metric

Discover metrics with `list_definitions` and inspect one with `get_definition`.
Pass the following argument to `query` after
[defining net revenue](help/define-a-metric.md).

```json
{"sql":"SELECT region, net_revenue FROM metrics.net_revenue ORDER BY net_revenue DESC"}
```

Both `query` and `execute_write` return `definitions_used`, an array of
`{"name":"net_revenue","version":3,"status":"governed"}` objects.
It is empty for ordinary SQL. Flag any `draft` entry when presenting results.
Terms have no SQL. Read them with `get_definition`.
Local mode keeps definitions in `opensnow_definitions` in `catalog.db`.
The single local user can save and certify them without a token.

### Safety defaults

- Read and write are separate tools. An agent holding only the `query`
  tool cannot change data through this server.
- The hosted path runs every call through the control plane. The
  token's scope decides: the default token scope is read, and a read
  token gets AccessDenied from `execute_write` at the control plane,
  not just at the tool split.
- Cost caps are per tenant and per agent database. Provisioning takes
  `cost_cap_units`, local mode takes the cap at open, and the engine
  enforces it. A query that hits the cap aborts and leaves a cost
  record with status cost_cap_exceeded.
- Provisioning is one call and returns a working token. The acceptance
  test measures it against the 5 second bar from the design; the
  control plane measured 0.20 seconds in slice 1.6.

## HTTP transport

Minimal HTTP/1.1, one request per connection, JSON in and out. The
binary runs it with `--http <addr>` plus the environment variables
`OPENSNOW_CONTROL_DATABASE_URL` (a Postgres URI) and
`OPENSNOW_WAREHOUSE` (a local warehouse path).

Routes:

- `GET /health` returns `{"status": "ok"}`.
- `POST /api/provision` with name, admin_login, admin_password and
  optional `cost_cap_units` and `sizing`. Returns the tenant id, namespace, and the
  one-time token.
- `POST /api/sizing` with an admin write token and, for example,
  `{"sizing":{"memory_bytes":2147483648,"max_concurrent":1}}`.
  Use the same field when provisioning or calling `update_sizing`.
- `POST /api/execute` with a Bearer token and `{"sql": ...}`. Returns
  result rows in the same JSON shape the MCP tools return, plus the
  metered outcome. The `definitions` field holds the exact definition
  snapshots used by the worksheet. A failed execution returns its own
  `cost_record` or null when rejected before admission.
- `GET /api/ai-provider` returns `provider` (null until saved), `month` and
  `functions`. Use `POST /api/ai-provider` to save the connection form,
  `POST /api/ai-provider/test` to test the form without saving, and
  `POST /api/ai-provider/delete` to remove it. POST requires an admin
  with write scope. Use HTTPS for remote providers. The credential is
  write-only in the API and stored in its own database column. Protect
  the database files and backups as secrets.
- `GET /api/tables`, `GET /api/cost-records`, and
  `GET /api/cost-summary`, all with a Bearer token.
- `POST /mcp` with the JSON-RPC body. A Bearer token is required for
  every tool except provision_database.
- The worksheets UI routes from slice 1.8, issue #11: `GET /` serves
  the UI page, `POST /api/sign-in`, `GET /api/session`,
  `POST /api/describe`, `POST /api/search`, and the worksheet routes
  `GET /api/worksheets`, `POST /api/worksheets`, and
  `POST /api/worksheets/delete`. See docs/WORKSHEETS-UI.md.

All definition routes use the same Bearer token. Any tenant member can
read or export definitions, including in a password session. Write access
requires a write token. The server checks admin status separately.

| Request | Input and response |
| --- | --- |
| `GET /api/definitions` | Returns a `definitions` array for the tenant. |
| `GET /api/definitions/{name}` | Returns one definition. Encode the first letter as `%65` for the literal name `export`. |
| `POST /api/definitions` | Send `definition_text` and optionally `id`. Returns the saved draft. |
| `POST /api/definitions/certify` | Send `name` and `status` as for `certify_definition`. Admin only. |
| `POST /api/definitions/delete` | Send `name`. Deleting a governed definition also requires the admin role. |
| `GET /api/definitions/export` | Returns one UTF-8 plain-text bundle with status, version and portable definition text. |

See [Analytics](ANALYTICS.md) for the chart and dashboard routes.

Error mapping is plain: 401 for authentication failure (the control
plane's opaque error, unchanged), 403 for access denied and cost cap,
409 for a duplicate tenant or user, 400 for bad input, 404 for an
unknown route, 500 otherwise.

Result rows are encoded as column names and types plus rows of display
strings, with null kept as null. Local and hosted use the same
encoding, so a result reads the same on either path.

## What is not here

- No OAuth. Section 6.3 names OAuth for hosted MCP at launch. This
  slice uses the scoped, revocable Bearer tokens from slice 1.6, which
  the control plane already checks on every call. OAuth is launch work
  on top of that token model, not a replacement for it.
- No MCP Registry or directory listing. Registration in the official
  MCP Registry and the Claude, Cursor, and VS Code directories is a
  launch-day step that needs Tom's accounts. Nothing in this slice
  submits anything anywhere.
- No confirmation prompts inside the server. The guard here is the
  read and write tool split, token scope, namespace isolation, and the
  cost cap. An agent host can still prompt before calling
  execute_write; that is the host's setting, not this server's claim.
- No TLS in this listener. The shipped Caddy reverse proxy terminates
  TLS in front of a loopback-only listener. See deploy/Caddyfile and
  docs/DEPLOYMENT.md for packaging, HTTPS checks, and the AWS runbook.
  This slice builds locally and deploys nothing.
- docs_search covers only the docs shipped in this repo. It is a
  grounding aid, not a web search.
- Describe reads a native or shared schema visible to the caller. Sample rows go through the execute path, the same
  choice issue #11 makes.

## Tests

`crates/opensnow-mcp/tests/mcp.rs` covers: the local MCP path end to
end (initialize, tool list, create, insert, query, sample, describe,
schema search, cost records and summary, docs search, provisioning
under 5 seconds), the read and write tool split, a cost cap abort
through the query tool, local against hosted on the same fixture and
compatibility queries with identical rows, and the HTTP routes
including a 401 for a missing token. The hosted tests follow the
control plane pattern and skip cleanly when Postgres on localhost:5433
is unreachable.

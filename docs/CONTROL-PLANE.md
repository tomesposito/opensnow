# Control plane

Slice 1.6, issue #9. The `opensnow-control` crate holds tenants, users,
and tokens in Postgres, and it owns the one authenticated execute path.
The in-process SQL endpoint and any future UI caller share the same auth
check. There was no HTTP transport and no UI in this slice. Transport
shipped in slice 1.9, issue #12; see docs/MCP.md.

## Schema

Schema setup is plain SQL in the crate, applied by `ensure_schema`. It is
idempotent and uses no migration framework. The control plane stores the following tables.

- tenants: id (text primary key), name (unique), status (active,
  suspended, or deleted), cost_cap_units, memory_bytes and max_concurrent (nullable bigints), namespace
  (unique), created_at, updated_at.
- users: id (text primary key), tenant_id (references tenants), login,
  credential_hash, role (admin or member), status, created_at,
  updated_at. Logins are unique within a tenant.
- tokens: id (text primary key), tenant_id (references tenants), user_id
  (references users), token_hash (unique), scopes (read, write, or both),
  revoked flag, expires_at, created_at, updated_at.
- query_cost_records: tenant_id (references tenants) and seq, unique
  together, SQL text, metric_refs, kind, status, rows and bytes returned, elapsed
  milliseconds, vCPU-seconds, cost in dollars, start time. Added in
  slice 1.7, issue #10. See docs/METERING.md.
- worksheets: id (text primary key), tenant_id (references tenants),
  user_id (references users), name, sql_text, created_at, updated_at.
  Added in slice 1.8, issue #11, for server-side saved worksheets.
  See docs/WORKSHEETS-UI.md.

- `dashboards` stores ordered worksheet IDs and the last refresh for one user.
- `definitions` stores shared terms and metrics, unique by tenant and name.
  The creator and certifier reference user IDs. Saves validate the text and
  unqualified SQL, increment the version and clear certification. See the
  [definition routes and permissions](MCP.md#http-transport).

Every tenant-scoped read filters by tenant id in the query itself.

## Provisioning

One call creates a tenant, its first admin user, and a first token with
write scope, in one transaction. It then creates the tenant's catalog
namespace and registers the tenant with the engine, using the cost cap and sizing
from the tenant record. If namespace creation or engine registration
fails, the tenant is marked deleted, so nothing half-provisioned can
authenticate.

The measured provisioning time in the acceptance test was 0.20 seconds
in the final verification run on this machine, well under the 5 second
bar from the design. The test asserts the bar on every run. Password
hashing is CPU-bound by design, so the dev profile builds the control
crate and its crypto crates optimized. See PINNED-STACK.md.

## Credentials and tokens

Passwords are never stored in plaintext. A password is stored as
PBKDF2-HMAC-SHA256 with 100,000 iterations and a random 16 byte salt, in
the form `pbkdf2-sha256$<iterations>$<salt hex>$<hash hex>`. The scheme
is built on the already locked hmac and sha2 crates. Verification uses a
constant time compare. A missing login still pays one verification
against a dummy hash.

Tokens are 32 random bytes, shown once at issue time with an `osn_`
prefix. Only the SHA-256 hash of a token is stored. The plaintext is
never stored or logged. A token has scopes and an expiry. The default
expiry is 24 hours. A token issued with no scopes requested gets read
only. Write scope implies read on the execute path. Tokens can be
revoked, and revocation takes effect on the next call.

Every authentication failure returns the same error. A wrong password, a
wrong token, an expired token, a revoked token, and a token or user on a
suspended or deleted tenant all fail the same way, so an unauthenticated
caller cannot tell which check failed or whether a login exists.

## Lifecycle

- Create: see Provisioning. Duplicate tenant names are rejected, and a
  duplicate user login within a tenant is rejected. A rejected duplicate
  does not disturb the existing records.
- Suspend: the tenant record is marked suspended and the tenant is
  unregistered from the engine. Authentication and query execution fail
  at once. Data and records stay intact. Unsuspend marks the tenant
  active and registers it with the engine again, with its data intact.
- Delete: the tenant record is marked deleted, all of its tokens are
  revoked in the same transaction, and the tenant is unregistered from
  the engine. Other tenants are unaffected.
- Restart: the engine starts empty when the hosted process restarts.
  An active tenant is registered again on its first query after the
  restart, with the cost cap and sizing from its tenant record, so its tokens
  work with no re-provisioning. Suspended and deleted tenants are not
  registered again.

Delete does not erase storage. The tenant row stays as a deleted
tombstone, so a deleted tenant's name stays taken. Its namespace, tables,
and snapshots in the catalog are not dropped. Full erase across
snapshots, clones, and shares is a later gap named in the design. This
slice does not claim it.

## Isolation

Each tenant gets its own catalog namespace at provisioning. The
namespace is `t` plus the first 16 hex characters of a SHA-256 hash of
the full tenant id. (An earlier derivation used a prefix of the id
itself; tenant ids are UUIDv7, whose prefix is mostly the creation
millisecond, so tenants provisioned in the same millisecond could
collide. Existing tenants keep the namespace stored in their row.)
If a namespace insert still collides, provisioning retries on a fresh
tenant id and, failing that, reports a namespace collision of its own
rather than a duplicate tenant name. Tables live under
`ice.<namespace>.<table>`.

The authenticated execute path checks the token, the tenant status, and
the scope before execution. Before the guard runs, the resolver replaces
each `metrics.<name>` table factor with the tenant's metric SELECT as a
derived table. A missing metric returns the same named error even if it
exists elsewhere. A term or a nested metric reference is invalid.
The guard walks the parsed statement and
qualifies every table reference to the caller's own namespace, including
mutation targets, sources, and nested queries. A name that points at another namespace is
rejected. Input rules fail closed: exactly one statement, plain
identifiers only, no comments, and only query, insert, create table,
drop, delete, update, and merge statements. Listing tables goes through the
catalog scoped to the caller's namespace.

After qualification, MERGE, UPDATE, and DELETE run through the storage
copy-on-write writer. Reads, CREATE TABLE, INSERT, and DROP stay on the
engine SQL path. Mutations use engine admission and cap checks and leave
one cost record, including failures after admission. A successful mutation
returns no batches and charges zero returned-row units. The tenant catalog
provider is refreshed before the next read so the same session sees the commit.

The isolation test proves the shape. Two tenants each create a table
named events and load different rows. Each reads back only its own rows.
Tenant B cannot list or query tenant A's table by a qualified name, and
A's token used against B's scope fails.

## Warehouse sizing

The final argument to `provision_tenant` is `Option<WarehouseSizing>`.
Hosted `POST /api/provision` and `provision_database` accept the same
optional `sizing` object alongside `cost_cap_units`. For the Gate 1 size
include `"sizing":{"memory_bytes":2147483648,"max_concurrent":1}`.
Both values must be positive integers that fit a Postgres bigint.
Concurrency plus queue capacity must fit the engine semaphore.
Invalid sizes fail before the tenant insert. Omission or null leaves
both columns null, as on existing rows after schema setup. These
tenants use 64 MiB and one running query.

An admin with write scope can send that object in
`{"sizing":{"memory_bytes":2147483648,"max_concurrent":1}}` to
`POST /api/sizing` or `update_sizing`. The token selects the tenant.
Use `{"sizing":null}` to restore defaults. Resizing replaces the active
pool and admission limits under the engine lock, preserving the cap,
charges, query history and attached catalogs. Cold and suspended tenants
use their stored size on first use or unsuspend.

## Cost caps

The tenant record's cost_cap_units is the value passed to the engine's
ResourceGroup at registration. A tenant provisioned with a small cap
hits CostCapExceeded through the authenticated path. Changing the cap on
the record re-registers an active tenant with the new value. That
re-registration resets the engine's cumulative cost counter, which lives
only for the registration. Dollar metering and per-query cost records
shipped in slice 1.7, issue #10: the authenticated execute path syncs
each tenant's records to the query_cost_records table, and cost_records
and cost_summary read them back per tenant. See docs/METERING.md.

## Limits

- HTTP transport and the MCP server shipped in slice 1.9, issue #12
  (docs/MCP.md). The worksheets and navigation UI shipped in slice
  1.8, issue #11 (docs/WORKSHEETS-UI.md); it is served by the
  transport, not by this crate.
- Dollar metering records live in query_cost_records and are read back
  through cost_records and cost_summary (docs/METERING.md).
  Dollar-denominated budgets are not built; the enforced cap is still
  cost_cap_units, counted in rows.
- No erase across snapshots, clones, and shares. Delete is a tombstone
  plus token revocation, as described above.
- The SQL guard is a guard, not a full SQL firewall. It accepts one
  statement with plain identifiers and qualifies the table names it
  finds. Anything it cannot parse or qualify is rejected, but exotic
  SQL shapes are refused rather than rewritten.
- Password authentication returns a read-scope principal. Write access
  needs a write-scope token.
- A tenant context in the engine is still a resource boundary, not a
  security sandbox. The control plane adds the auth and namespace layer
  on top of it. It does not change what the engine context itself is.

## Tests

The control crate has 3 unit tests for credentials and 13 integration
tests against throwaway Postgres databases on localhost:5433:
provisioning under five seconds, token and password auth outcomes,
tenant isolation, suspend and unsuspend, delete, cost cap enforcement,
duplicate rejection, metering records read back in dollars per
tenant, mutations through the storage writer, and tenant survival of
a hosted restart. The stored-token assertion checks that the
database holds a hash, not the returned plaintext.

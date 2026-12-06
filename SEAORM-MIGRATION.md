# Migrating the store to SeaORM

## What there is today

- `norte-code-protocol/src/sqlite.rs` (2277 lines): the `SessionDirectory` and `Store` traits implemented for `InMemoryDirectory` and `SqliteStore`, plus the schema, the migrations and every query.
- `norte-code-protocol/src/store.rs`: `Store`, `SessionDirectory`, `StoreError`, `Commit`, `Node`, `Session`.
- `norte-code-raep/src/host/uploads_sqlite.rs`: the upload index, on its own connection.
- `rusqlite 0.37` (`bundled`) is the driver, with hand-written SQL strings and hand-written row mapping (`request_row`, `request_record`, and one tuple type per query).
- Eight tables (`sessions`, `nodes`, `blobs`, `logical_sessions`, `settings`, `effects`, `costs`, `requests`), created by one `CREATE TABLE IF NOT EXISTS` script.
- Async is faked by `self.run(...)` handing a closure to a blocking thread; every query clones its arguments into the closure.

## Why SeaORM

- Entities give the columns one definition, so a query and the struct it fills cannot drift.
- Its query builder replaces the string SQL, which is where the ledger's filter code just broke (`duration_ms>=60000` split on the wrong `=`).
- Transactions and relations are typed, and the schema can be generated from the entities instead of hand-maintained.

## Non-goals

- The `Store` and `SessionDirectory` traits stay: they are the boundary the service uses, and the in-memory implementation must keep working for tests.
- No behaviour change: the wire shapes, the RAEP frames and the file layout stay as they are.
- The session database keeps its path and its data.

## Plan

### Phase 0: prepare (no new dependency)

1. Freeze the current behaviour with tests: a round trip that writes every table through the current store and reads it back, run against a copy of a real `sessions.db`, so a migration can be checked by comparing the dumps.
2. Split `sqlite.rs` by domain (`sessions`, `nodes`, `blobs`, `costs`, `requests`, `effects`, `settings`) so each piece migrates and is reviewed on its own. It is one 2277-line file today.

### Phase 1: bring SeaORM in beside rusqlite

3. Add `sea-orm` (with its `sqlx-sqlite` runtime) to `norte-code-protocol`, keeping `rusqlite` for the parts not yet migrated.
4. Declare the eight entities in a new `norte-code-protocol/src/entity/` module, one file per table: `sessions`, `nodes`, `blobs`, `logical_sessions`, `settings`, `effects`, `costs`, `requests`. Columns and types come from the `SCHEMA` string, and `requests` also from `RequestRecord`.
5. Connect with `Database::connect("sqlite://...")` where `SqliteStore::open` is today, and turn on foreign keys and WAL exactly as the current code does, so the file behaves the same.
6. Decide the schema owner: generate the tables from the entities (`Schema::create_table_from_entity`) for a fresh database, and keep the existing `CREATE TABLE IF NOT EXISTS` path for a database that already exists. A test opens an old file and checks every entity query works against it.

### Phase 2: migrate the read paths

7. Rewrite `requests_filtered` and `requests_query` on the entity query builder: `Request::find().filter(...).order_by(...).limit()/offset()`. The `RequestQuery` wire type stays; only the translation to a SeaORM condition changes, and its tests move with it.
8. Rewrite the simple reads (`sessions`, `costs`, `settings`, `effects`) and drop their tuple row types and `From`/`TryFrom` conversions.
9. Rewrite the node graph reads (`nodes`, `blobs`, `ancestors`) and check the recursion and ordering against the frozen tests.

### Phase 3: migrate the write paths

10. Rewrite the commits: `Store::commit` becomes a SeaORM transaction with the same compare-and-swap (read the version, insert the nodes, update the session, fail with the same `StoreError::Conflict` when the version moved).
11. Rewrite `record_request`, `record_cost`, `record_effect_*`, `logical_sessions` and the pin migration, each with its test.
12. Move the upload index in `norte-code-raep` to SeaORM last, or keep it on rusqlite if it stays isolated.

### Phase 4: remove rusqlite

13. Delete `rusqlite` from both `Cargo.toml` files, and every hand-written SQL string and tuple row type left in `sqlite.rs`.
14. Rename `SqliteStore` if the name no longer fits, or keep it: it is still a SQLite store.

## Risks and how to handle them

- **Two drivers on one file**: SeaORM (sqlx) and rusqlite use separate pools and locking. During phases 1 to 3 a mixed process could see `database is locked`. Mitigate by migrating one domain at a time and never mixing drivers inside one transaction, or by opening two connections with a busy timeout.
- **Async runtime**: sqlx needs a Tokio reactor. The service already runs one (`run_server`), but `SqliteStore` is also used from tests and from `InMemoryDirectory` paths with no runtime. Each migrated call has to run where a runtime exists, or the connection has to be created per use.
- **The bundled SQLite**: rusqlite compiles its own SQLite; sqlx links a system one. Check that the installed version supports what the schema uses, or keep the bundled build through sqlx's own `sqlite` feature.
- **Behaviour drift**: `RequestStatus::parse` refuses an unknown word on purpose and `session_owner` trusts one service over another. Those decisions have tests and must survive the rewrite.

## Definition of done

- `cargo tree` shows no `rusqlite` in `norte-code-protocol`.
- The frozen round-trip tests pass against an old database file.
- `cargo test --workspace`, `clippy` and the skill-recipe check are green.
- The request ledger's filters, order and pagination answer the same as today for every column.

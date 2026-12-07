# laravel-operations

One-time data operations for [Laravel for Rust](https://github.com/laravel/rust-framework)
(`laravel-rust` 0.2), tracked like migrations: adding or revoking permissions, re-running a seeder
that changed, backfills. A port of
[TimoKoerber/laravel-one-time-operations](https://github.com/TimoKoerber/laravel-one-time-operations):
its operation settings (`$async`, `$queue`, `$tag`), its commands (`operations:process`,
`operations:show`, `operations:make`) and their options. See
[Coverage of the PHP package](#coverage-of-the-php-package).

Each operation runs once per target and the deploy runs the pending ones, here or on the queue. A
synchronous run is recorded in the same transaction as its change. On top of the PHP package it
adds tenants and manual operations. Works with or without tenants.

## Install

```toml
[dependencies]
laravel = { package = "laravel-rust", version = "0.2" }
laravel-operations = "0.2"
```

The crate enables `laravel-rust`'s `database-sqlite` driver by default; pick yours with
`default-features = false, features = ["database-postgres"]` (or `database-mysql`).

1. Add the tracking table to your migrations:

   ```rust
   // database/migrations/2026_12_01_000000_create_one_time_operations_table.rs
   pub async fn migrate(tx: &mut laravel::db::AnyTransaction<'_>) -> laravel::Result<()> {
       laravel_operations::migrate(tx, "one_time_operations").await
   }
   ```

   One row per operation and target (a UUIDv7 `id`, `name`, `target`, `mode`, `processed_at`,
   unique on `name + target`), so a database shared by every tenant keeps a single table. With a schema per
   tenant, run the same migration in each schema.

2. List the operations in `src/operations.rs`, keeping the `// operations:make` line:

   ```rust
   pub fn all() -> laravel_operations::Operations {
       laravel_operations::operations!("database/operations" => [
           "2026_10_07_134934_fill_acme_billing_address",
           // operations:make
       ])
   }
   ```

3. Register the provider:

   ```rust
   laravel::Application::configure()
       .with_providers(|providers| {
           providers.add(laravel_operations::service_provider(crate::operations::all()));
       })
   ```

4. Give `--isolated` a cache store every process shares. laravel-rust's default `CACHE_STORE` is
   `memory`, which each process keeps on its own, so `--isolated` refuses it. With the `database`
   store, add its tables (`cache` and `cache_locks`) in a migration of their own:

   ```rust
   // database/migrations/2026_12_01_000001_create_cache_table.rs
   laravel::cache::tables!();
   ```

   then set `CACHE_STORE=database`, or `OPERATIONS_ISOLATION_STORE=database` to lock there while
   the app caches elsewhere. A `redis` store needs no table, but needs laravel-rust's `redis`
   feature (`laravel = { package = "laravel-rust", version = "0.2", features = ["redis"] }`):
   without it the store fails on first use.

5. Add `operations:process --isolated` to the deploy, after `migrate`.

Rust compiles operations in, so there is no runtime `require` of PHP files: `operations!` includes
each file at compile time, in a module of its own. Like `laravel::db::migrations!`, adding a file
doesn't rebuild the crate by itself; print `cargo::rerun-if-changed=database/operations` from
`build.rs`.

## Writing an operation

```sh
cargo run -- operations:make grant_export_permission
```

creates `<UTC timestamp>_grant_export_permission.rs` in the directory the `operations!` list compiles
(`database/operations` above) and adds it to the list:

```rust
use laravel_operations as operations;

pub struct GrantExportPermission {}

impl operations::Operation for GrantExportPermission {
    fn scope(&self) -> operations::Scope {
        operations::Scope::Tenant
    }

    fn mode(&self) -> operations::Mode {
        operations::Mode::Automatic
    }

    fn tenants(&self) -> &[&str] {
        &[]
    }

    fn is_async(&self) -> bool {
        false
    }

    fn queue(&self) -> ::core::option::Option<&str> {
        None
    }

    fn tag(&self) -> ::core::option::Option<&str> {
        None
    }

    async fn process(&self, _target: &operations::Target) -> laravel::Result<()> {
        Ok(())
    }
}

pub fn operation() -> GrantExportPermission {
    GrantExportPermission {}
}
```

| Method | Values | Effect |
|---|---|---|
| `scope` | `Central` / `Tenant` | Runs once centrally, or once in each tenant. Without tenants both run once in the app database. |
| `tenants` | tenant keys, or empty | Restricts a `Tenant` operation to those tenants; empty targets every tenant. Without tenants, a restricted operation never runs. |
| `mode` | `Automatic` / `Manual` | `Automatic` runs on `operations:process`; `Manual` only when named. |
| `is_async` | `false` / `true` | PHP's `$async`: `true` pushes a `ProcessOperationJob` to the queue instead of running it. `false` by default (PHP: `true`), see below. |
| `queue` | a queue name, or `None` | PHP's `$queue`: the queue an asynchronous run is pushed to; `None` lets the connection choose. |
| `tag` | a tag, or `None` | PHP's `$tag`: `operations:process --tag` runs only the operations with one of the given tags. |

`operations:make --essential` (or `-e`) writes only `process`, leaving every setting at its
default, as PHP's essential stub does.

`process` gets the [`Target`] it runs in. It runs inside the target's context and inside the
transaction that records it: queries on the default connection join that transaction, so a
failing operation leaves neither its changes nor a record behind and runs again next time.

A tenant created after an operation's timestamp is skipped on the bulk run, since its seeders are
expected to carry the change; naming it with `--tenants` runs the operation there anyway.

### Asynchronous operations

An asynchronous operation is recorded when it is queued, as in PHP. The job is pushed in the
transaction that records it, and the queue holds it until that transaction commits, so a run that
fails to record pushes nothing. The worker finds the operation by name in the registered
`Operations`, enters the target's context and runs `process` in a database transaction. A job that
fails stays recorded: retry it with `queue:retry`, or run the operation again with `--rerun`.

The default is synchronous, unlike PHP, so a failing operation leaves neither its changes nor a
record behind. Return `true` from `is_async`, or pass `--async`, to queue it.

Customise the generated file by publishing `stubs/operation.stub` in the app (`{{ struct }}` is
the type name). Included files can't use `//!` comments or inner attributes.

## Commands

| Command | What it does |
|---|---|
| `operations:process` | Runs the pending automatic operations: central first, then each tenant. A failure stops the operations after it on that target and the command fails; a central failure skips the tenants, while a tenant whose context or tracking table can't be reached is reported and the other tenants still run. `--tenants=` restricts the tenants visited. |
| `operations:process <name>` | Runs one operation (a path or `.rs` suffix is accepted). A manual tenant operation needs `--tenants=` and asks for confirmation unless `--force`. Where it already ran, it asks whether to process it again; `--rerun` does so without asking. `--pretend` lists what would run. |
| `operations:process --tag=<tag>` | Runs only the pending operations with one of the tags (repeat it). An empty tag is refused. |
| `operations:process --async` / `--sync` | Queues, or runs here, every operation, whatever `is_async` says. Both together are refused. |
| `operations:process --queue=<queue>` | The queue asynchronous operations go to, instead of their `queue`. |
| `operations:process --test` | Processes the operations without recording them, so they stay pending. |
| `operations:show [pending] [processed] [disposed] [--tenants=]` | Lists every operation per target with its status, when it ran and its tag. `disposed` are operations recorded but no longer registered. |
| `operations:status [--pending] [--tenants=]` | Lists every operation per target with its mode and what ran. |
| `operations:make <name> [--essential]` | Creates an operation from the stub and registers it before `// operations:make`. `make:operation` is an alias. |

`--tenants` repeats (`--tenants=acme --tenants=globex`) or takes commas (`--tenants=acme,globex`).
An empty `--tenants=` is refused rather than read as every tenant. `--isolated` takes the
`operations:process` lock in the cache store `OPERATIONS_ISOLATION_STORE` names (the default store
when unset) and fails when another run holds it; the lock expires after `isolation_lock_minutes`.
The store must be shared by every process (database or redis): `--isolated` refuses `memory`, which
each process keeps on its own and is laravel-rust's default `CACHE_STORE`.

## Configuration

The `OperationsConfig` section, read from the environment unless the app sets it in
`with_config`:

| Field | Env | Default |
|---|---|---|
| `directory` | `OPERATIONS_DIRECTORY` | `database/operations`, used only without a registry |
| `registry` | `OPERATIONS_REGISTRY` | `src/operations.rs` |
| `table` | `OPERATIONS_TABLE` | `one_time_operations` |
| `isolation_store` | `OPERATIONS_ISOLATION_STORE` | the default cache store |
| `isolation_lock_minutes` | `OPERATIONS_ISOLATION_LOCK_MINUTES` | `15` |

## Tenants

`Operations::targets` takes an `OperationTargets` implementation; the default,
`SingleDatabaseTargets`, has no tenants and runs everything in the app database.

```rust
pub trait OperationTargets: Send + Sync + 'static {
    fn central(&self) -> Target;
    fn tenants<'a>(&'a self, keys: &'a [String]) -> BoxFuture<'a, laravel::Result<Vec<Target>>>;
    fn run<'a>(&'a self, target: &'a Target, work: BoxFuture<'a, laravel::Result<()>>)
        -> BoxFuture<'a, laravel::Result<()>>;
    fn tracking_table(&self, target: &Target, table: &str) -> String { table.to_owned() }
}
```

A `Target` carries the key, the creation time (for the "written before the tenant existed" rule)
and, with `Target::with_tenant`, the tenant itself for `run` to read back with `tenant_as::<T>()`.
Override `tracking_table` to qualify the table per tenant (a schema-per-tenant `OperationTargets`
returns `<schema>.one_time_operations`).

The crate does not depend on any tenancy library. An adapter for `laravel-tenancy`
(single database, `tenant_id`) looks like this:

```rust
use laravel_operations::{BoxFuture, Error, OperationTargets, Target};
use laravel_tenancy::{Tenant, TenantModel};

struct TenancyTargets;

impl OperationTargets for TenancyTargets {
    fn central(&self) -> Target {
        Target::central()
    }

    fn tenants<'a>(&'a self, keys: &'a [String]) -> BoxFuture<'a, laravel::Result<Vec<Target>>> {
        Box::pin(async move {
            let tenants = Tenant::query().order_by(Tenant::id).get().await?;
            let found: Vec<Target> = tenants
                .into_iter()
                .filter(|tenant| keys.is_empty() || keys.contains(&tenant.id.to_string()))
                .map(|tenant| {
                    Target::tenant(tenant.id.to_string())
                        .created_at(tenant.created_at)
                        .with_tenant(tenant)
                })
                .collect();
            let unknown: Vec<String> = keys
                .iter()
                .filter(|key| !found.iter().any(|target| target.key() == key.as_str()))
                .cloned()
                .collect();
            if unknown.is_empty() { Ok(found) } else { Err(Error::UnknownTenants(unknown).into()) }
        })
    }

    fn run<'a>(&'a self, target: &'a Target, work: BoxFuture<'a, laravel::Result<()>>)
        -> BoxFuture<'a, laravel::Result<()>>
    {
        Box::pin(async move {
            match target.tenant_as::<Tenant>() {
                Some(tenant) => laravel_tenancy::run(tenant, || work).await?,
                None => work.await, // central
            }
        })
    }
}
```

With one shared table, every target's records live together and the `target` column keeps them
apart, so no per-tenant migration is needed.

## Testing

```sh
cargo test
```

The suite runs the commands with `#[laravel::test(app = sqlite)]` on a file-backed SQLite database,
with two fake tenants that each have their own tracking table, and asserts with
`MakesConsoleRequests` and `InteractsWithDatabase`.

## Coverage of the PHP package

| Feature of `timokoerber/laravel-one-time-operations` | Status |
| --- | --- |
| Operation files, timestamped, run once and recorded in a tracking table | done (compiled in with `operations!`) |
| `$async`, `$queue`, `$tag` | done (`is_async`, `queue`, `tag`; `is_async` defaults to `false`) |
| `OneTimeOperationProcessJob` | done (`ProcessOperationJob`) |
| `operations:process` and `operations:process <name>` | done |
| Confirmation before processing a processed operation again | done (`--rerun` skips it) |
| `--test`, `--async`, `--sync`, `--queue=`, `--tag=*` | done |
| `--isolated` (`Isolatable`) | done (a cache lock; the store must be shared) |
| `operations:show` with the `pending`, `processed` and `disposed` filters | done |
| `operations:make` with `--essential` and the `make:operation` alias | done |
| Published stubs | done (`stubs/operation.stub`, `stubs/operation-essential.stub`) |
| `config/one-time-operations.php`: `directory`, `table` | done (`OperationsConfig`) |
| `config/one-time-operations.php`: `connection` | not ported: records are written on the target's default connection, in the same transaction as the operation (use `OperationTargets` for tenants) |
| `dispatched` column (`sync` / `async`) | not ported: the table has `mode` and `target` instead (see [Migrating PHP tracking tables](#migrating-php-tracking-tables)) |
| `vendor:publish` of config and migration | not applicable: the section and the migration helper replace it |

Additions: tenant and central targets, manual operations, `operations:status`, `--tenants`,
`--pretend` and `--force`.

## Differences from the PHP package

- Operations are Rust types compiled in through `operations!`, not files loaded at runtime;
  `operations:make` also edits the list.
- Operations are synchronous by default (PHP: asynchronous), and a synchronous run records the
  operation in the same transaction as its changes.
- The tracking table adds a `target` column (ids stay UUIDv7, as in PHP), so one table can serve
  every tenant of a single database. See [Migrating PHP tracking tables](#migrating-php-tracking-tables).
- No `vendor:publish`: the migration helper, the stub and the configuration section replace it.
- No ready-made `StanclTenancyTargets`; tenancy plugs in through `OperationTargets` (see above).

## Migrating PHP tracking tables

The PHP package's table (`operations` by default) has an auto-increment `id`, `name`, `dispatched`
and `processed_at`, one table per database. Here the table has a UUIDv7 `id`, `name`, `target`,
`mode` and `processed_at`, unique on `name` and `target`, and every read filters on `target`, so
the PHP rows can't be used as they are: their operations would run again. For each existing table,
in one migration and before the first `operations:process`:

1. Create the new table with `laravel_operations::migrate` (under another name than the PHP
   table, or rename the PHP table first).
2. Copy each PHP row: a new `id` (`laravel::str::uuid7()`), its `name` and `processed_at`,
   `mode` `automatic`, and `target` set to the key of the target the table belongs to: `central`
   for the central database, the tenant key (the value `OperationTargets::tenants` returns as
   `Target::key`) for a tenant's database. `dispatched` isn't kept.
3. Point `OPERATIONS_TABLE` at the new table. To merge per-tenant tables into one shared table,
   copy every tenant's rows into it with their `target` filled in step 2.

Run `operations:status` afterwards: everything that already ran must show as `processed`.

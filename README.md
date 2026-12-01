# laravel-operations

One-time data operations for [Laravel for Rust](https://github.com/laravel/rust-framework)
(`laravel-rust` 0.1), tracked like migrations: adding or revoking permissions, re-running a seeder
that changed, backfills. A port of a Laravel one-time operations package (inspired by
TimoKoerber/laravel-one-time-operations).

Each operation runs once per target, is recorded in the same transaction as its change, and the
deploy runs the pending ones. Works with or without tenants.

## Install

```toml
[dependencies]
laravel = { package = "laravel-rust", version = "0.1" }
laravel-operations = { path = "../laravel-operations-rs" } # not published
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
   feature (`laravel = { package = "laravel-rust", version = "0.1", features = ["redis"] }`):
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

`process` gets the [`Target`] it runs in. It runs inside the target's context and inside the
transaction that records it: queries on the default connection join that transaction, so a
failing operation leaves neither its changes nor a record behind and runs again next time.

A tenant created after an operation's timestamp is skipped on the bulk run, since its seeders are
expected to carry the change; naming it with `--tenants` runs the operation there anyway.

Customise the generated file by publishing `stubs/operation.stub` in the app (`{{ struct }}` is
the type name). Included files can't use `//!` comments or inner attributes.

## Commands

| Command | What it does |
|---|---|
| `operations:process` | Runs the pending automatic operations: central first, then each tenant. A failure stops the operations after it on that target and the command fails; a central failure skips the tenants, while a tenant whose context or tracking table can't be reached is reported and the other tenants still run. `--tenants=` restricts the tenants visited. |
| `operations:process <name>` | Runs one operation (a path or `.rs` suffix is accepted). A manual tenant operation needs `--tenants=` and asks for confirmation unless `--force`. `--rerun` runs it again where it already ran; `--pretend` lists what would run. |
| `operations:status [--pending] [--tenants=]` | Lists every operation per target with what ran and what is pending. |
| `operations:make <name>` | Creates an operation from the stub and registers it before `// operations:make`. |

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

## Differences from the PHP package

- Operations are Rust types compiled in through `operations!`, not files loaded at runtime;
  `operations:make` also edits the list.
- The tracking table adds a `target` column (ids stay UUIDv7, as in PHP), so one table can serve
  every tenant of a single database. See [Migrating PHP tracking tables](#migrating-php-tracking-tables).
- No `vendor:publish`: the migration helper, the stub and the configuration section replace it.
- No ready-made `StanclTenancyTargets`; tenancy plugs in through `OperationTargets` (see above).

## Migrating PHP tracking tables

The PHP table has `id`, `name` (unique), `mode` and `processed_at`, one table per target. Every read
here filters on `target`, so rows without it look unprocessed and their operations would run again.
For each existing tracking table, in one migration and before the first `operations:process`:

1. Add `target` and fill it with the key of the target that table belongs to: `central` for the
   central table, the tenant key (the value `OperationTargets::tenants` returns as `Target::key`)
   for each tenant's table.
2. Replace the unique index on `name` with one on `name` and `target`; with the old index, a table
   shared by several tenants refuses the second tenant's record.
3. To merge per-tenant tables into one shared table, copy the rows with their `target` filled in
   step 1, then point `tracking_table` at the shared table.

Run `operations:status` afterwards: everything that already ran must show as `processed`.

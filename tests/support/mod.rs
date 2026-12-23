#![allow(dead_code)]

use laravel::Application;
use laravel::db;
use laravel::testing::MakesConsoleRequests;
use laravel::time::Timestamp;
use laravel_operations::{BoxFuture, Error, OperationTargets, Operations, Target};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Mutex;

laravel::db::migrations!(fn migrations = "tests/migrations");

/// What operations ran, as `name@target`, and the target `FakeTenantTargets::run` entered.
#[derive(Debug, Default)]
pub struct Audit {
    ran: Mutex<Vec<String>>,
    current: Mutex<Option<String>>,
}

impl Audit {
    pub fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.ran.lock().unwrap())
    }
}

/// Called by the fixture operations: records the run, checking it happens inside its target.
pub async fn record(name: &str, target: &Target) -> laravel::Result<()> {
    let audit = laravel::resolve::<Audit>().await?;
    let current = audit.current.lock().unwrap().clone();
    if let Some(current) = current {
        assert_eq!(
            current,
            target.key(),
            "{name} ran outside its target's context"
        );
    }
    audit
        .ran
        .lock()
        .unwrap()
        .push(format!("{name}@{}", target.key()));
    Ok(())
}

pub async fn write_widget(name: &str) -> laravel::Result<()> {
    db::table("widgets")
        .insert(db::values! { name: name })
        .await?;
    Ok(())
}

pub const TENANTS: [&str; 2] = ["acme", "globex"];

/// Two tenants created on 2026-01-01, each with its own tracking table.
#[derive(Debug)]
pub struct FakeTenantTargets;

impl OperationTargets for FakeTenantTargets {
    fn central(&self) -> Target {
        Target::central()
    }

    fn tenants<'a>(&'a self, keys: &'a [String]) -> BoxFuture<'a, laravel::Result<Vec<Target>>> {
        Box::pin(async move {
            let unknown: Vec<String> = keys
                .iter()
                .filter(|key| !TENANTS.contains(&key.as_str()))
                .cloned()
                .collect();
            if !unknown.is_empty() {
                return Err(Error::UnknownTenants(unknown).into());
            }
            let created_at: Timestamp = "2026-01-01T00:00:00Z".parse()?;
            Ok(TENANTS
                .iter()
                .filter(|tenant| keys.is_empty() || keys.iter().any(|key| key == *tenant))
                .map(|tenant| Target::tenant(*tenant).created_at(created_at))
                .collect())
        })
    }

    fn run<'a>(
        &'a self,
        target: &'a Target,
        work: BoxFuture<'a, laravel::Result<()>>,
    ) -> BoxFuture<'a, laravel::Result<()>> {
        Box::pin(async move {
            let audit = laravel::resolve::<Audit>().await?;
            *audit.current.lock().unwrap() = Some(target.key().to_owned());
            let result = work.await;
            *audit.current.lock().unwrap() = None;
            result
        })
    }

    fn tracking_table(&self, target: &Target, table: &str) -> String {
        if target.is_central() {
            table.to_owned()
        } else {
            format!("{}_{table}", target.key())
        }
    }
}

/// [`FakeTenantTargets`], except that entering `acme`'s context fails, as a lost connection would.
#[derive(Debug)]
pub struct BrokenAcmeTargets;

impl OperationTargets for BrokenAcmeTargets {
    fn central(&self) -> Target {
        FakeTenantTargets.central()
    }

    fn tenants<'a>(&'a self, keys: &'a [String]) -> BoxFuture<'a, laravel::Result<Vec<Target>>> {
        FakeTenantTargets.tenants(keys)
    }

    fn run<'a>(
        &'a self,
        target: &'a Target,
        work: BoxFuture<'a, laravel::Result<()>>,
    ) -> BoxFuture<'a, laravel::Result<()>> {
        if target.key() == "acme" {
            return Box::pin(async { Err(laravel::Error::msg("acme's database is unreachable")) });
        }
        FakeTenantTargets.run(target, work)
    }

    fn tracking_table(&self, target: &Target, table: &str) -> String {
        FakeTenantTargets.tracking_table(target, table)
    }
}

/// The mixed fixtures with a tenant whose context can't be entered.
pub fn broken_acme_app() -> Application {
    application(mixed().targets(BrokenAcmeTargets))
}

fn application(operations: Operations) -> Application {
    application_with_cache(operations, "database")
}

/// The isolation lock needs a store every process shares, so tests use the database store.
fn application_with_cache(operations: Operations, cache_store: &str) -> Application {
    configured(operations, &[("CACHE_STORE", cache_store)], |_| {})
}

/// The server the suite runs on, as its `DB_CONNECTION` and URL: PostgreSQL when `POSTGRES_URL` is
/// set, else MySQL when `MYSQL_URL` is set, else none, for SQLite.
fn server() -> Option<(&'static str, String)> {
    let url = |name| std::env::var(name).ok().filter(|url| !url.is_empty());
    url("POSTGRES_URL")
        .map(|url| ("pgsql", url))
        .or_else(|| url("MYSQL_URL").map(|url| ("mysql", url)))
}

/// The URL of an empty database of the running test's own: a SQLite file, or a database created
/// on the server, whose name is the same each time so that running the suite again replaces it.
/// `name` tells apart the databases of one test.
pub fn fresh_database(name: &str) -> String {
    let Some((connection, url)) = server() else {
        let directory = tempfile::tempdir().unwrap().keep();
        let file = directory.join(format!("{name}.sqlite"));
        return format!("sqlite://{}?mode=rwc", file.display());
    };
    let mut hasher = DefaultHasher::new();
    (std::thread::current().name(), name).hash(&mut hasher);
    let database = format!("operations_test_{:016x}", hasher.finish());

    let host = url.find("://").expect("a database URL") + 3;
    let path = url[host..].find('/').expect("a database in the URL") + host + 1;
    let query = url[path..].find('?').map_or(url.len(), |at| path + at);
    let fresh = format!("{}{database}{}", &url[..path], &url[query..]);

    // On a thread of its own: the caller already runs inside a runtime.
    std::thread::spawn(move || {
        let force = if connection == "pgsql" {
            " WITH (FORCE)"
        } else {
            ""
        };
        let admin = Application::configure()
            .for_testing(std::env::temp_dir())
            .with_env("DB_CONNECTION", connection)
            .with_env("DATABASE_URL", url)
            .create();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(admin.scope(async || {
                for sql in [
                    format!("DROP DATABASE IF EXISTS {database}{force}"),
                    format!("CREATE DATABASE {database}"),
                ] {
                    db::default_connection()?
                        .query(db::AssertSqlSafe(sql))
                        .unprepared()
                        .await?;
                }
                Ok::<_, laravel::Error>(())
            }))
            .unwrap();
    })
    .join()
    .unwrap();
    fresh
}

/// A test application on its own database with `envs` and a configuration callback on top.
pub fn configured(
    operations: Operations,
    envs: &[(&str, &str)],
    configure: impl Fn(&mut laravel::config::Config) + Send + Sync + 'static,
) -> Application {
    configured_on(&fresh_database("app"), operations, envs, configure)
}

/// [`configured`], on the database at `url`.
pub fn configured_on(
    url: &str,
    operations: Operations,
    envs: &[(&str, &str)],
    configure: impl Fn(&mut laravel::config::Config) + Send + Sync + 'static,
) -> Application {
    let directory = tempfile::tempdir().unwrap().keep();
    Application::configure()
        .for_testing(&directory)
        .with_env("CACHE_STORE", "database")
        .with_env(
            "DB_CONNECTION",
            server().map_or("sqlite", |(connection, _)| connection),
        )
        .with_env("DATABASE_URL", url)
        .with_envs(
            envs.iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned())),
        )
        .with_config(move |config, _env| configure(config))
        .with_providers(|providers| {
            providers.add(laravel_operations::service_provider(operations));
        })
        .with_services(|services| {
            services.instance(Audit::default());
        })
        .with_migrations(migrations())
        .create()
}

/// The mixed fixtures in two fake tenants.
pub fn mixed_app() -> Application {
    application(mixed().targets(FakeTenantTargets))
}

/// The mixed fixtures with the per-process `memory` cache store.
pub fn memory_cache_app() -> Application {
    application_with_cache(mixed().targets(FakeTenantTargets), "memory")
}

pub fn central_failing_app() -> Application {
    application(
        laravel_operations::operations!("tests/operations/central_failing" => [
            "2099_01_01_000001_central_failing",
            "2099_01_01_000002_tenant_after_central",
        ])
        .targets(FakeTenantTargets),
    )
}

/// Operations made from the stub under the names of the types the crate exports: the stub must
/// compile whatever the operation is called. Its placeholder `process` has nothing to await.
#[allow(clippy::unused_async_trait_impl)]
pub fn stub_names() -> Operations {
    laravel_operations::operations!("tests/operations/stub_names" => [
        "2099_01_01_000002_ok",
        "2099_01_01_000004_mode",
        "2099_01_01_000005_scope",
        "2099_01_01_000006_target",
        "2099_01_01_000007_some",
        "2099_01_01_000009_operation",
        "2099_01_01_000010_option",
    ])
}

/// Tagged, untagged and asynchronous central operations, without tenants.
pub fn parity_app() -> Application {
    application(parity_operations())
}

/// [`parity_app`] on the `sync` queue connection, which runs a job as soon as it is pushed.
pub fn parity_sync_queue_app() -> Application {
    configured(parity_operations(), &[("QUEUE_CONNECTION", "sync")], |_| {})
}

/// Tagged, untagged and asynchronous central operations.
pub fn parity_operations() -> Operations {
    laravel_operations::operations!("tests/operations/parity" => [
        "2099_01_01_000001_billing_tagged",
        "2099_01_01_000002_untagged",
        "2099_01_01_000003_reports_async",
    ])
}

/// The mixed fixtures without tenants.
pub fn single_app() -> Application {
    application(mixed())
}

pub fn failing_app() -> Application {
    application(
        laravel_operations::operations!("tests/operations/failing" => [
            "2099_01_01_000001_tenant_failing",
            "2099_01_01_000002_tenant_after_failure",
        ])
        .targets(FakeTenantTargets),
    )
}

pub fn business_duplicate_app() -> Application {
    application(
        laravel_operations::operations!("tests/operations/business_duplicate" => [
            "2099_01_01_000001_business_duplicate",
        ])
        .targets(FakeTenantTargets),
    )
}

pub fn before_tenants_app() -> Application {
    application(
        laravel_operations::operations!("tests/operations/before_tenants" => [
            "2000_01_01_000001_older_than_tenants",
        ])
        .targets(FakeTenantTargets),
    )
}

fn mixed() -> Operations {
    laravel_operations::operations!("tests/operations/mixed" => [
        "2099_01_01_000001_central_automatic",
        "2099_01_01_000002_tenant_automatic",
        "2099_01_01_000003_globex_only_automatic",
        "2099_01_01_000004_tenant_manual",
        "2099_01_01_000005_central_manual",
        // operations:make
    ])
}

/// Run the migrations; every test starts with it.
pub async fn migrate(app: &Application) {
    app.command("migrate --no-interaction")
        .await
        .assert_successful();
}

/// What ran since the last call.
pub async fn ran(app: &Application) -> Vec<String> {
    app.resolve::<Audit>().await.take()
}

/// The operations recorded for a target, in name order.
pub async fn processed_in(app: &Application, target: &str) -> Vec<String> {
    let table = if target == "central" {
        "one_time_operations".to_owned()
    } else {
        format!("{target}_one_time_operations")
    };
    let target = target.to_owned();
    app.scope(async move || {
        db::table(table.as_str())
            .filter(db::col("target").eq(target))
            .order_by(db::col("name").asc())
            .pluck::<String>("name")
            .await
    })
    .await
    .unwrap()
}

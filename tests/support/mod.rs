#![allow(dead_code)]

use laravel::Application;
use laravel::db;
use laravel::testing::MakesConsoleRequests;
use laravel::time::Timestamp;
use laravel_operations::{BoxFuture, Error, OperationTargets, Operations, Target};
use std::sync::Mutex;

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

fn application(operations: Operations) -> Application {
    let directory = tempfile::tempdir().unwrap().keep();
    Application::configure()
        .for_testing(&directory)
        .with_env("DB_CONNECTION", "sqlite")
        .with_env(
            "DATABASE_URL",
            format!(
                "sqlite://{}?mode=rwc",
                directory.join("app.sqlite").display()
            ),
        )
        .with_providers(|providers| {
            providers.add(laravel_operations::service_provider(operations));
        })
        .with_services(|services| {
            services.instance(Audit::default());
        })
        .with_migrations(laravel::db::migrations!("tests/migrations"))
        .create()
}

/// The mixed fixtures in two fake tenants.
pub fn sqlite() -> Application {
    application(mixed().targets(FakeTenantTargets))
}

/// The mixed fixtures without tenants.
pub fn sqlite_single() -> Application {
    application(mixed())
}

pub fn sqlite_failing() -> Application {
    application(
        laravel_operations::operations!("tests/operations/failing" => [
            "2099_01_01_000001_tenant_failing",
            "2099_01_01_000002_tenant_after_failure",
        ])
        .targets(FakeTenantTargets),
    )
}

pub fn sqlite_business_duplicate() -> Application {
    application(
        laravel_operations::operations!("tests/operations/business_duplicate" => [
            "2099_01_01_000001_business_duplicate",
        ])
        .targets(FakeTenantTargets),
    )
}

pub fn sqlite_before_tenants() -> Application {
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

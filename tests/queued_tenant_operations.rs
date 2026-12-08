//! The queued job of a tenant operation: it runs in its tenant's context, entered afresh on the
//! worker, and fails when the tenant is gone.

mod support;

use laravel::testing::prelude::*;
use laravel_operations::{BoxFuture, Error, OperationTargets, ProcessOperationJob, Target};
use support::*;

fn queued_in_fake_tenants() -> Application {
    configured(
        laravel_operations::operations!("tests/operations/tenant_async" => [
            "2099_01_01_000001_tenant_queued",
        ])
        .targets(FakeTenantTargets),
        &[("QUEUE_CONNECTION", "sync")],
        |_| {},
    )
}

#[laravel::test(app = queued_in_fake_tenants)]
async fn a_queued_tenant_operation_runs_in_each_tenants_context(app: Application) {
    migrate(&app).await;

    app.command("operations:process")
        .await
        .assert_successful()
        .assert_output_contains("2099_01_01_000001_tenant_queued [acme] DISPATCHED");

    // `support::record` checks the operation ran inside the target the targets entered.
    assert_eq!(
        ran(&app).await,
        ["tenant_queued@acme", "tenant_queued@globex"]
    );
    assert_eq!(
        processed_in(&app, "acme").await,
        ["2099_01_01_000001_tenant_queued"]
    );
    assert_eq!(
        processed_in(&app, "globex").await,
        ["2099_01_01_000001_tenant_queued"]
    );
}

#[laravel::test(app = queued_in_fake_tenants)]
async fn a_queued_job_for_a_tenant_that_is_gone_fails(app: Application) {
    migrate(&app).await;

    let error = app
        .scope(async || {
            laravel::queue::dispatch_sync(ProcessOperationJob {
                operation: "2099_01_01_000001_tenant_queued".to_owned(),
                target: "initech".to_owned(),
                central: false,
                run_id: None,
            })
            .await
        })
        .await
        .unwrap_err();

    assert_eq!(
        error.downcast_ref::<Error>(),
        Some(&Error::UnknownTenants(vec!["initech".to_owned()]))
    );
    assert_eq!(ran(&app).await, Vec::<String>::new());
}

/// Like a tenancy library, keeps the current tenant in the context and skips initializing it
/// when the context already names it; counts every initialization.
#[derive(Debug)]
struct ContextTenantTargets;

const CURRENT: &str = "operations-test-tenant";

impl OperationTargets for ContextTenantTargets {
    fn central(&self) -> Target {
        Target::central()
    }

    fn tenants<'a>(&'a self, keys: &'a [String]) -> BoxFuture<'a, laravel::Result<Vec<Target>>> {
        FakeTenantTargets.tenants(keys)
    }

    fn run<'a>(
        &'a self,
        target: &'a Target,
        work: BoxFuture<'a, laravel::Result<()>>,
    ) -> BoxFuture<'a, laravel::Result<()>> {
        Box::pin(async move {
            if target.is_central() {
                return work.await;
            }
            let current: Option<String> = laravel::context::get_hidden(CURRENT);
            if current.as_deref() != Some(target.key()) {
                record("initialized", target).await?;
                laravel::context::add_hidden(CURRENT, target.key());
            }
            let result = work.await;
            laravel::context::forget_hidden(CURRENT);
            result
        })
    }

    fn tracking_table(&self, target: &Target, table: &str) -> String {
        FakeTenantTargets.tracking_table(target, table)
    }
}

fn queued_in_context_tenants() -> Application {
    configured(
        laravel_operations::operations!("tests/operations/tenant_async" => [
            "2099_01_01_000001_tenant_queued",
        ])
        .targets(ContextTenantTargets),
        &[("QUEUE_CONNECTION", "sync")],
        |_| {},
    )
}

#[laravel::test(app = queued_in_context_tenants)]
async fn the_job_carries_no_tenant_context_so_the_worker_initializes_the_tenant(app: Application) {
    migrate(&app).await;

    app.command("operations:process --tenants=acme")
        .await
        .assert_successful();

    // Listing the pending operations and recording the queued run, then running the job, each
    // enter `acme` afresh: a job pushed from inside `acme` would carry its context and skip the
    // job's one.
    assert_eq!(
        ran(&app).await,
        ["initialized@acme", "initialized@acme", "tenant_queued@acme",]
    );
}

#[laravel::test(app = queued_in_context_tenants)]
async fn a_synchronous_bulk_run_enters_each_tenant_once(app: Application) {
    migrate(&app).await;

    app.command("operations:process --tenants=acme --sync")
        .await
        .assert_successful();

    assert_eq!(ran(&app).await, ["initialized@acme", "tenant_queued@acme"]);
}

#[laravel::test(app = queued_in_context_tenants)]
async fn a_synchronous_named_run_enters_its_tenant_once(app: Application) {
    migrate(&app).await;

    app.command("operations:process 2099_01_01_000001_tenant_queued --tenants=acme --sync")
        .await
        .assert_successful()
        .assert_output_contains("2099_01_01_000001_tenant_queued [acme] DONE");

    assert_eq!(ran(&app).await, ["initialized@acme", "tenant_queued@acme"]);
}

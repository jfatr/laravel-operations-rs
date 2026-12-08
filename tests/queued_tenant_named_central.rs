//! A tenant whose key is `central` gets its queued operation run in its own context, not the
//! central one.
#![allow(clippy::unused_async_trait_impl)]

mod support;

use laravel::testing::prelude::*;
use laravel_operations::{BoxFuture, OperationTargets, Operations, Target};
use std::sync::Mutex;
use support::*;

/// Where the operation ran: the key and whether the target was the central one.
static SEEN: Mutex<Vec<(String, bool)>> = Mutex::new(Vec::new());

struct TenantOperation;

impl laravel_operations::Operation for TenantOperation {
    async fn process(&self, target: &Target) -> laravel::Result<()> {
        SEEN.lock()
            .unwrap()
            .push((target.key().to_owned(), target.is_central()));
        Ok(())
    }
}

/// One tenant, keyed `central`, sharing the application's tracking table.
#[derive(Debug)]
struct TenantKeyedCentral;

impl OperationTargets for TenantKeyedCentral {
    fn central(&self) -> Target {
        Target::central()
    }

    fn tenants<'a>(&'a self, _keys: &'a [String]) -> BoxFuture<'a, laravel::Result<Vec<Target>>> {
        Box::pin(async { Ok(vec![Target::tenant("central")]) })
    }

    fn run<'a>(
        &'a self,
        _target: &'a Target,
        work: BoxFuture<'a, laravel::Result<()>>,
    ) -> BoxFuture<'a, laravel::Result<()>> {
        work
    }
}

fn sqlite_tenant_keyed_central() -> Application {
    configured(
        Operations::new()
            .add("2099_01_01_000001_tenant_operation", TenantOperation)
            .targets(TenantKeyedCentral),
        &[("QUEUE_CONNECTION", "sync")],
        |_| {},
    )
}

#[laravel::test(app = sqlite_tenant_keyed_central)]
async fn a_queued_operation_of_a_tenant_keyed_central_runs_in_the_tenant(app: Application) {
    migrate(&app).await;

    app.command("operations:process").await.assert_successful();

    assert_eq!(*SEEN.lock().unwrap(), [("central".to_owned(), false)]);
}

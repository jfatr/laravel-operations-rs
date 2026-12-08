//! The dispatch chosen in the target's context is the one the push uses.
#![allow(clippy::unused_async_trait_impl)]

mod support;

use laravel::queue;
use laravel::testing::prelude::*;
use laravel_operations::ProcessOperationJob;
use laravel_operations::{BoxFuture, OperationTargets, Operations, Scope, Target};
use std::sync::atomic::{AtomicBool, Ordering};
use support::*;

/// Set while the target's context is entered, as a tenancy context value would be.
static IN_TARGET: AtomicBool = AtomicBool::new(false);

struct QueuedInTarget;

impl laravel_operations::Operation for QueuedInTarget {
    fn scope(&self) -> Scope {
        Scope::Central
    }

    fn is_async(&self) -> bool {
        IN_TARGET.load(Ordering::SeqCst)
    }

    async fn process(&self, _target: &Target) -> laravel::Result<()> {
        Ok(())
    }
}

#[derive(Debug)]
struct FlaggingTargets;

impl OperationTargets for FlaggingTargets {
    fn central(&self) -> Target {
        Target::central()
    }

    fn tenants<'a>(&'a self, _keys: &'a [String]) -> BoxFuture<'a, laravel::Result<Vec<Target>>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn run<'a>(
        &'a self,
        _target: &'a Target,
        work: BoxFuture<'a, laravel::Result<()>>,
    ) -> BoxFuture<'a, laravel::Result<()>> {
        Box::pin(async move {
            IN_TARGET.store(true, Ordering::SeqCst);
            let result = work.await;
            IN_TARGET.store(false, Ordering::SeqCst);
            result
        })
    }
}

fn sqlite_flagging_targets() -> Application {
    configured(
        Operations::new()
            .add("2099_01_01_000001_queued_in_target", QueuedInTarget)
            .targets(FlaggingTargets),
        &[],
        |_| {},
    )
}

#[laravel::test(app = sqlite_flagging_targets)]
async fn a_run_queued_in_the_target_context_is_pushed(app: Application) {
    migrate(&app).await;
    let queue = app.scope(async || queue::fake()).await;

    app.command("operations:process")
        .await
        .assert_successful()
        .assert_output_contains("DISPATCHED");

    queue.assert_pushed_times::<ProcessOperationJob>(1);
}

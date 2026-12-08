//! An asynchronous operation is recorded as a queued run before its job is pushed. When the push
//! fails, the run stays recorded but not completed, so it is still due: the next run pushes it
//! again under the same `run_id`, and nothing is lost.

mod support;

use laravel::testing::prelude::*;
use support::*;

fn sqlite_central_failing_sync_queue() -> Application {
    configured(
        laravel_operations::operations!("tests/operations/central_failing" => [
            "2099_01_01_000001_central_failing",
            "2099_01_01_000002_tenant_after_central",
        ])
        .targets(FakeTenantTargets),
        &[("QUEUE_CONNECTION", "sync")],
        |_| {},
    )
}

#[laravel::test(app = sqlite_central_failing_sync_queue)]
async fn a_failed_push_keeps_the_run_queued_and_the_next_run_pushes_it_again(app: Application) {
    migrate(&app).await;

    app.command("operations:process --async")
        .await
        .assert_failed()
        .assert_error_output_contains(
            "2099_01_01_000001_central_failing [central]: recorded, but its job could not be \
             queued, so it stays due",
        );

    assert_eq!(ran(&app).await, ["central_failing@central"]);
    assert_eq!(
        processed_in(&app, "central").await,
        ["2099_01_01_000001_central_failing"]
    );
    app.command("operations:show queued")
        .await
        .assert_successful()
        .assert_output_contains("2099_01_01_000001_central_failing");

    app.command("operations:process --async")
        .await
        .assert_failed()
        .assert_error_output_contains("recorded, but its job could not be queued");
    assert_eq!(ran(&app).await, ["central_failing@central"]);
}

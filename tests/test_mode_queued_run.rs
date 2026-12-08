//! `--test` leaves alone a run already queued and waiting for its job, as PHP's test mode only
//! processes unrecorded operations.

mod support;

use laravel::queue;
use laravel::testing::prelude::*;
use laravel_operations::ProcessOperationJob;
use support::*;

#[laravel::test(app = sqlite_parity)]
async fn test_mode_does_not_push_a_run_already_waiting_for_its_job(app: Application) {
    migrate(&app).await;
    let queue = app.scope(async || queue::fake()).await;

    app.command("operations:process --tag=reports")
        .await
        .assert_successful();
    queue.assert_pushed_times::<ProcessOperationJob>(1);

    app.command("operations:process --test --tag=reports")
        .await
        .assert_successful();

    queue.assert_not_pushed_where::<ProcessOperationJob>(|job| job.run_id.is_none());
}

#[laravel::test(app = sqlite_parity)]
async fn test_mode_skips_a_named_operation_whose_run_is_queued(app: Application) {
    migrate(&app).await;
    let queue = app.scope(async || queue::fake()).await;

    app.command("operations:process --tag=reports")
        .await
        .assert_successful();

    app.command("operations:process 2099_01_01_000003_reports_async --test")
        .await
        .assert_successful()
        .assert_output_contains("2099_01_01_000003_reports_async [central] QUEUED");

    queue.assert_pushed_times::<ProcessOperationJob>(1);
}

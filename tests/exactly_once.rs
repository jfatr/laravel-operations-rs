//! A queued run happens once: its job claims the run in the tracking table in the transaction
//! that does the work, so a second delivery, a job pushed again, or the job of a superseded run
//! does nothing.

mod support;

use laravel::db;
use laravel::queue;
use laravel::testing::prelude::*;
use laravel_operations::ProcessOperationJob;
use support::*;

const REPORTS: &str = "2099_01_01_000003_reports_async";

/// The run recorded for the reports operation: its `run_id` and whether it completed.
async fn reports_run(app: &Application) -> (Option<String>, bool) {
    app.scope(async || {
        let row: (Option<String>, Option<laravel::time::Timestamp>) =
            db::table("one_time_operations")
                .select(["run_id", "completed_at"])
                .filter(db::col("name").eq(REPORTS))
                .first()
                .await?
                .expect("the reports operation is recorded");
        Ok::<_, laravel::Error>((row.0, row.1.is_some()))
    })
    .await
    .unwrap()
}

async fn deliver(app: &Application, run_id: &str) {
    let run_id = run_id.to_owned();
    app.scope(async move || {
        queue::dispatch_sync(ProcessOperationJob {
            operation: REPORTS.to_owned(),
            target: "central".to_owned(),
            central: true,
            run_id: Some(run_id),
        })
        .await
    })
    .await
    .unwrap();
}

#[laravel::test(app = sqlite_parity)]
async fn a_redelivered_job_runs_the_operation_once(app: Application) {
    migrate(&app).await;
    let fake = app.scope(async || queue::fake()).await;

    app.command("operations:process --tag=reports")
        .await
        .assert_successful()
        .assert_output_contains(&format!("{REPORTS} [central] DISPATCHED"));
    let (run_id, completed) = reports_run(&app).await;
    let run_id = run_id.expect("a queued run has a run_id");
    assert!(!completed);
    fake.assert_pushed_where::<ProcessOperationJob>(|job| {
        job.run_id.as_deref() == Some(run_id.as_str())
    });
    app.command("operations:show queued")
        .await
        .assert_successful()
        .assert_output_contains(REPORTS);

    // The fake records `dispatch_sync` too; drop it to run the job.
    drop(fake);
    deliver(&app, &run_id).await;
    deliver(&app, &run_id).await;

    assert_eq!(ran(&app).await, ["reports_async@central"]);
    assert!(reports_run(&app).await.1);
    app.command("operations:show processed")
        .await
        .assert_successful()
        .assert_output_contains(REPORTS);
}

#[laravel::test(app = sqlite_parity)]
async fn a_queued_run_not_completed_is_pushed_again_under_its_run_id(app: Application) {
    migrate(&app).await;
    let fake = app.scope(async || queue::fake()).await;

    app.command("operations:process --tag=reports")
        .await
        .assert_successful();
    app.command("operations:process --tag=reports")
        .await
        .assert_successful()
        .assert_output_contains(&format!("{REPORTS} [central] DISPATCHED again"));

    let run_id = reports_run(&app).await.0.unwrap();
    fake.assert_pushed_times::<ProcessOperationJob>(2);
    fake.assert_not_pushed_where::<ProcessOperationJob>(|job| {
        job.run_id.as_deref() != Some(run_id.as_str())
    });

    drop(fake);
    deliver(&app, &run_id).await;
    deliver(&app, &run_id).await;
    assert_eq!(ran(&app).await, ["reports_async@central"]);

    app.command("operations:process --tag=reports")
        .await
        .assert_successful()
        .assert_output_missing("DISPATCHED");
}

#[laravel::test(app = sqlite_parity)]
async fn the_job_of_a_superseded_run_does_nothing(app: Application) {
    migrate(&app).await;
    let fake = app.scope(async || queue::fake()).await;

    app.command("operations:process --tag=reports")
        .await
        .assert_successful();
    let old = reports_run(&app).await.0.unwrap();
    app.command(&format!("operations:process {REPORTS} --rerun"))
        .await
        .assert_successful();
    let new = reports_run(&app).await.0.unwrap();
    assert_ne!(old, new);

    drop(fake);
    deliver(&app, &old).await;
    assert_eq!(ran(&app).await, Vec::<String>::new());
    deliver(&app, &new).await;
    assert_eq!(ran(&app).await, ["reports_async@central"]);
}

#[laravel::test(app = sqlite_parity)]
async fn running_a_queued_run_here_claims_it_so_its_job_does_nothing(app: Application) {
    migrate(&app).await;
    let fake = app.scope(async || queue::fake()).await;

    app.command("operations:process --tag=reports")
        .await
        .assert_successful();
    let run_id = reports_run(&app).await.0.unwrap();

    app.command("operations:process --tag=reports --sync")
        .await
        .assert_successful()
        .assert_output_contains(&format!("{REPORTS} [central] DONE"));
    assert_eq!(ran(&app).await, ["reports_async@central"]);
    assert_eq!(reports_run(&app).await, (None, true));

    drop(fake);
    deliver(&app, &run_id).await;
    assert_eq!(ran(&app).await, Vec::<String>::new());
}

#[laravel::test(app = sqlite_parity_sync_queue)]
async fn on_the_sync_connection_the_job_claims_the_run_recorded_before_its_push(app: Application) {
    migrate(&app).await;

    app.command("operations:process --tag=reports")
        .await
        .assert_successful()
        .assert_output_contains(&format!("{REPORTS} [central] DISPATCHED"));

    assert_eq!(ran(&app).await, ["reports_async@central"]);
    let (run_id, completed) = reports_run(&app).await;
    assert!(run_id.is_some());
    assert!(completed);
}

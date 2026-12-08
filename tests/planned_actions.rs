//! What `operations:process` plans for an operation, by its state (never recorded, or a queued run
//! waiting for its job), how it runs (here or on the queue) and the run's flags.

mod support;

use laravel::queue;
use laravel::testing::prelude::*;
use laravel_operations::ProcessOperationJob;
use support::*;

const BILLING: &str = "2099_01_01_000001_billing_tagged";
const REPORTS: &str = "2099_01_01_000003_reports_async";

/// One run's expectations: its output line, what ran, the jobs it pushed (with a `run_id` or
/// not), and what is recorded afterwards.
struct Case {
    command: String,
    line: String,
    ran: &'static [&'static str],
    pushed_with_run: usize,
    pushed_without_run: usize,
    recorded: &'static [&'static str],
}

async fn check(app: &Application, case: &Case) {
    let fake = app.scope(async || queue::fake()).await;
    app.command(&case.command)
        .await
        .assert_successful()
        .assert_output_contains(&case.line);
    assert_eq!(ran(app).await, case.ran, "{}", case.command);
    fake.assert_pushed_times::<ProcessOperationJob>(case.pushed_with_run + case.pushed_without_run);
    if case.pushed_without_run == 0 {
        fake.assert_not_pushed_where::<ProcessOperationJob>(|job| job.run_id.is_none());
    }
    if case.pushed_with_run == 0 {
        fake.assert_not_pushed_where::<ProcessOperationJob>(|job| job.run_id.is_some());
    }
    assert_eq!(
        processed_in(app, "central").await,
        case.recorded,
        "{}",
        case.command
    );
}

#[laravel::test(app = sqlite_parity)]
async fn a_never_recorded_operation_by_flag(app: Application) {
    migrate(&app).await;
    let cases = [
        Case {
            command: "operations:process --tag=billing --pretend".to_owned(),
            line: format!("{BILLING} [central] WOULD RUN"),
            ran: &[],
            pushed_with_run: 0,
            pushed_without_run: 0,
            recorded: &[],
        },
        Case {
            command: "operations:process --tag=billing --test".to_owned(),
            line: format!("{BILLING} [central] DONE"),
            ran: &["billing_tagged@central"],
            pushed_with_run: 0,
            pushed_without_run: 0,
            recorded: &[],
        },
        Case {
            command: "operations:process --tag=reports --pretend".to_owned(),
            line: format!("{REPORTS} [central] WOULD RUN"),
            ran: &[],
            pushed_with_run: 0,
            pushed_without_run: 0,
            recorded: &[],
        },
        Case {
            command: "operations:process --tag=reports --test".to_owned(),
            line: format!("{REPORTS} [central] DISPATCHED"),
            ran: &[],
            pushed_with_run: 0,
            pushed_without_run: 1,
            recorded: &[],
        },
        Case {
            command: "operations:process --tag=billing".to_owned(),
            line: format!("{BILLING} [central] DONE"),
            ran: &["billing_tagged@central"],
            pushed_with_run: 0,
            pushed_without_run: 0,
            recorded: &[BILLING],
        },
        Case {
            command: "operations:process --tag=reports".to_owned(),
            line: format!("{REPORTS} [central] DISPATCHED"),
            ran: &[],
            pushed_with_run: 1,
            pushed_without_run: 0,
            recorded: &[BILLING, REPORTS],
        },
    ];
    for case in &cases {
        check(&app, case).await;
    }
}

#[laravel::test(app = sqlite_parity)]
async fn a_queued_run_waiting_for_its_job_by_flag(app: Application) {
    migrate(&app).await;
    let first = app.scope(async || queue::fake()).await;
    app.command("operations:process --tag=reports")
        .await
        .assert_successful();
    drop(first);

    let cases = [
        Case {
            command: "operations:process --tag=reports --pretend".to_owned(),
            line: format!("{REPORTS} [central] WOULD RUN"),
            ran: &[],
            pushed_with_run: 0,
            pushed_without_run: 0,
            recorded: &[REPORTS],
        },
        Case {
            command: "operations:process --tag=reports --test".to_owned(),
            line: format!("{REPORTS} [central] QUEUED, its job will run it"),
            ran: &[],
            pushed_with_run: 0,
            pushed_without_run: 0,
            recorded: &[REPORTS],
        },
        Case {
            command: format!("operations:process {REPORTS} --test"),
            line: format!("{REPORTS} [central] QUEUED, its job will run it"),
            ran: &[],
            pushed_with_run: 0,
            pushed_without_run: 0,
            recorded: &[REPORTS],
        },
        Case {
            command: "operations:process --tag=reports".to_owned(),
            line: format!("{REPORTS} [central] DISPATCHED again"),
            ran: &[],
            pushed_with_run: 1,
            pushed_without_run: 0,
            recorded: &[REPORTS],
        },
        Case {
            command: "operations:process --tag=reports --sync".to_owned(),
            line: format!("{REPORTS} [central] DONE"),
            ran: &["reports_async@central"],
            pushed_with_run: 0,
            pushed_without_run: 0,
            recorded: &[REPORTS],
        },
    ];
    for case in &cases {
        check(&app, case).await;
    }
}

#[laravel::test(app = sqlite_parity)]
async fn a_completed_operation_named_with_rerun_by_flag(app: Application) {
    migrate(&app).await;
    app.command("operations:process --tag=billing --tag=reports --sync")
        .await
        .assert_successful();
    assert_eq!(
        ran(&app).await,
        ["billing_tagged@central", "reports_async@central"]
    );

    let cases = [
        Case {
            command: format!("operations:process {REPORTS} --rerun --pretend"),
            line: format!("{REPORTS} [central] WOULD RUN"),
            ran: &[],
            pushed_with_run: 0,
            pushed_without_run: 0,
            recorded: &[BILLING, REPORTS],
        },
        Case {
            command: format!("operations:process {REPORTS} --rerun --test"),
            line: format!("{REPORTS} [central] DISPATCHED"),
            ran: &[],
            pushed_with_run: 0,
            pushed_without_run: 1,
            recorded: &[BILLING, REPORTS],
        },
        Case {
            command: format!("operations:process {BILLING} --rerun --test"),
            line: format!("{BILLING} [central] DONE"),
            ran: &["billing_tagged@central"],
            pushed_with_run: 0,
            pushed_without_run: 0,
            recorded: &[BILLING, REPORTS],
        },
        Case {
            command: format!("operations:process {BILLING} --rerun"),
            line: format!("{BILLING} [central] DONE"),
            ran: &["billing_tagged@central"],
            pushed_with_run: 0,
            pushed_without_run: 0,
            recorded: &[BILLING, REPORTS],
        },
        Case {
            command: format!("operations:process {REPORTS} --rerun"),
            line: format!("{REPORTS} [central] DISPATCHED"),
            ran: &[],
            pushed_with_run: 1,
            pushed_without_run: 0,
            recorded: &[BILLING, REPORTS],
        },
    ];
    for case in &cases {
        check(&app, case).await;
    }
}

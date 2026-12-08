//! The PHP package's settings and options: `$async`, `$queue`, `$tag`, `--test`, `--sync`,
//! `--async`, `--queue`, `--tag`, `operations:show` and `operations:make --essential`.

mod support;

use laravel::queue;
use laravel::testing::prelude::*;
use laravel_operations::ProcessOperationJob;
use support::*;

const BILLING: &str = "2099_01_01_000001_billing_tagged";
const UNTAGGED: &str = "2099_01_01_000002_untagged";
const REPORTS: &str = "2099_01_01_000003_reports_async";

#[laravel::test(app = sqlite_parity)]
async fn tag_processes_only_the_pending_operations_with_one_of_the_tags(app: Application) {
    migrate(&app).await;
    let queue = app.scope(async || queue::fake()).await;

    app.command("operations:process --tag=billing")
        .await
        .assert_successful()
        .assert_output_contains(&format!("{BILLING} [central] DONE"));

    assert_eq!(ran(&app).await, ["billing_tagged@central"]);
    assert_eq!(processed_in(&app, "central").await, [BILLING]);
    queue.assert_nothing_pushed();

    app.command("operations:process --tag=billing --tag=reports")
        .await
        .assert_successful();
    assert_eq!(processed_in(&app, "central").await, [BILLING, REPORTS]);
    queue.assert_pushed_times::<ProcessOperationJob>(1);
}

#[laravel::test(app = sqlite_parity)]
async fn an_empty_tag_is_refused(app: Application) {
    migrate(&app).await;

    app.command("operations:process --tag=")
        .await
        .assert_failed()
        .assert_error_output_contains("Do not provide empty tags");
    assert_eq!(processed_in(&app, "central").await, Vec::<String>::new());
}

#[laravel::test(app = sqlite_parity)]
async fn sync_and_async_together_are_refused(app: Application) {
    migrate(&app).await;

    app.command("operations:process --sync --async")
        .await
        .assert_failed()
        .assert_error_output_contains("either with --sync or --async");
    assert_eq!(processed_in(&app, "central").await, Vec::<String>::new());
}

#[laravel::test(app = sqlite_parity)]
async fn an_async_operation_is_recorded_and_pushed_to_its_queue(app: Application) {
    migrate(&app).await;
    let queue = app.scope(async || queue::fake()).await;

    app.command("operations:process")
        .await
        .assert_successful()
        .assert_output_contains(&format!("{REPORTS} [central] DISPATCHED"));

    assert_eq!(
        ran(&app).await,
        ["billing_tagged@central", "untagged@central"]
    );
    assert_eq!(
        processed_in(&app, "central").await,
        [BILLING, UNTAGGED, REPORTS]
    );
    queue.assert_pushed_where::<ProcessOperationJob>(|job| {
        job.operation == REPORTS && job.target == "central" && job.queue() == "reports"
    });
}

#[laravel::test(app = sqlite_parity)]
async fn async_pushes_every_operation_and_queue_overrides_the_operations_queue(app: Application) {
    migrate(&app).await;
    let queue = app.scope(async || queue::fake()).await;

    app.command("operations:process --async --queue=deploy")
        .await
        .assert_successful();

    assert_eq!(ran(&app).await, Vec::<String>::new());
    assert_eq!(
        processed_in(&app, "central").await,
        [BILLING, UNTAGGED, REPORTS]
    );
    queue.assert_pushed_times::<ProcessOperationJob>(3);
    queue.assert_not_pushed_where::<ProcessOperationJob>(|job| job.queue() != "deploy");
}

#[laravel::test(app = sqlite_parity)]
async fn sync_runs_an_async_operation_here(app: Application) {
    migrate(&app).await;
    let queue = app.scope(async || queue::fake()).await;

    app.command("operations:process --sync")
        .await
        .assert_successful();

    assert_eq!(
        ran(&app).await,
        [
            "billing_tagged@central",
            "untagged@central",
            "reports_async@central"
        ]
    );
    queue.assert_nothing_pushed();
}

#[laravel::test(app = sqlite_parity_sync_queue)]
async fn the_queued_job_runs_the_operation_in_its_target(app: Application) {
    migrate(&app).await;

    app.command("operations:process --tag=reports")
        .await
        .assert_successful();

    assert_eq!(ran(&app).await, ["reports_async@central"]);
    assert_eq!(processed_in(&app, "central").await, [REPORTS]);
}

#[laravel::test(app = sqlite_parity)]
async fn test_mode_runs_the_operations_without_recording_them(app: Application) {
    migrate(&app).await;

    app.command("operations:process --test --sync")
        .await
        .assert_successful()
        .assert_error_output_contains("Testmode!");
    assert_eq!(ran(&app).await.len(), 3);
    assert_eq!(processed_in(&app, "central").await, Vec::<String>::new());

    app.command("operations:process --sync")
        .await
        .assert_successful();
    assert_eq!(ran(&app).await.len(), 3);
}

#[laravel::test(app = sqlite_parity)]
async fn a_processed_operation_named_again_runs_once_confirmed(app: Application) {
    migrate(&app).await;
    app.command(&format!("operations:process {UNTAGGED}"))
        .await
        .assert_successful();
    assert_eq!(ran(&app).await, ["untagged@central"]);

    app.command(&format!("operations:process {UNTAGGED}"))
        .expects_confirmation(
            format!("{UNTAGGED} [central] was processed before. Process it again?"),
            true,
        )
        .await
        .assert_successful();
    assert_eq!(ran(&app).await, ["untagged@central"]);
}

#[laravel::test(app = sqlite_parity)]
async fn show_lists_pending_processed_and_disposed_operations_with_their_tags(app: Application) {
    migrate(&app).await;
    app.command(&format!("operations:process {BILLING}"))
        .await
        .assert_successful();
    app.scope(async || {
        laravel::db::table("one_time_operations")
            .insert(laravel::db::values! {
                id: laravel::str::uuid7(),
                name: "2098_01_01_000001_removed",
                target: "central",
                mode: "automatic",
                processed_at: laravel::now().timestamp(),
            })
            .await
    })
    .await
    .unwrap();

    let all = app.command("operations:show").await;
    all.assert_successful();
    let listed = rows(all.output());
    assert_eq!(
        listed
            .iter()
            .map(|row| (row[0].as_str(), row[2].as_str()))
            .collect::<Vec<_>>(),
        [
            ("2098_01_01_000001_removed", "disposed"),
            (BILLING, "processed"),
            (UNTAGGED, "pending"),
            (REPORTS, "pending"),
        ]
    );
    assert_eq!(listed[1].last().map(String::as_str), Some("billing"));

    let filtered = app.command("operations:show PENDING disposed").await;
    filtered.assert_successful();
    assert_eq!(
        rows(filtered.output())
            .iter()
            .map(|row| row[0].as_str())
            .collect::<Vec<_>>(),
        ["2098_01_01_000001_removed", UNTAGGED, REPORTS]
    );

    app.command("operations:show done")
        .await
        .assert_failed()
        .assert_error_output_contains("Allowed filters: pending|processed|disposed");
}

fn rows(output: &str) -> Vec<Vec<String>> {
    output
        .lines()
        .filter(|line| line.contains("_0000"))
        .map(|line| {
            line.split_whitespace()
                .filter(|cell| cell.chars().any(char::is_alphanumeric))
                .map(ToOwned::to_owned)
                .collect()
        })
        .collect()
}

#[laravel::test]
async fn make_essential_writes_only_process_and_make_operation_is_an_alias() {
    let directory = tempfile::tempdir().unwrap();
    let app = laravel::Application::configure()
        .for_testing(directory.path())
        .with_env("OPERATIONS_DIRECTORY", "ops")
        .with_providers(|providers| {
            providers.add(laravel_operations::service_provider(
                laravel_operations::Operations::new(),
            ));
        })
        .create();

    app.command("make:operation backfill --essential")
        .await
        .assert_successful();
    let written: Vec<_> = std::fs::read_dir(directory.path().join("ops"))
        .unwrap()
        .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect();
    assert_eq!(
        written,
        [laravel_operations::ESSENTIAL_STUB.replace("{{ struct }}", "Backfill")]
    );
}

#[test]
#[allow(clippy::unused_async_trait_impl)] // The placeholder `process` has nothing to await.
fn an_operation_is_asynchronous_by_default_as_in_php() {
    struct Defaults;

    impl laravel_operations::Operation for Defaults {
        async fn process(&self, _target: &laravel_operations::Target) -> laravel::Result<()> {
            Ok(())
        }
    }

    let operations = laravel_operations::Operations::new().add("defaults", Defaults);
    let operation = &operations.all()[0];
    assert!(operation.is_async());
    assert_eq!(operation.queue(), Some("default"));
    assert_eq!(operation.tag(), None);
}

#[laravel::test(app = sqlite_parity)]
async fn an_operation_without_its_own_queue_goes_to_the_default_queue_as_in_php(app: Application) {
    migrate(&app).await;
    let queue = app.scope(async || queue::fake()).await;

    app.command("operations:process --async --tag=billing")
        .await
        .assert_successful();

    queue.assert_pushed_where::<ProcessOperationJob>(|job| {
        job.operation == BILLING && job.queue() == "default"
    });
}

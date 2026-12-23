//! `operations:process`, ported from the PHP package's `ProcessOperationsCommandTest`.

mod support;

use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use laravel_operations::{ISOLATION_LOCK, OperationLog, Operations, Target};
use support::*;

#[laravel::test(app = mixed_app)]
async fn a_deploy_run_processes_the_automatic_operations_of_each_target_and_leaves_the_manual_ones_pending(
    app: Application,
) {
    migrate(&app).await;

    app.command("operations:process")
        .await
        .assert_successful()
        .assert_output_contains("2099_01_01_000002_tenant_automatic [acme] DONE")
        .assert_error_output_contains("manual operation run(s) pending");

    assert_eq!(
        ran(&app).await,
        [
            "central_automatic@central",
            "tenant_automatic@acme",
            "tenant_automatic@globex",
            "globex_only_automatic@globex",
        ]
    );
    assert_eq!(
        processed_in(&app, "central").await,
        ["2099_01_01_000001_central_automatic"]
    );
    assert_eq!(
        processed_in(&app, "acme").await,
        ["2099_01_01_000002_tenant_automatic"]
    );
    assert_eq!(
        processed_in(&app, "globex").await,
        [
            "2099_01_01_000002_tenant_automatic",
            "2099_01_01_000003_globex_only_automatic"
        ]
    );
    app.assert_database_has(
        "acme_one_time_operations",
        json!({ "name": "2099_01_01_000002_tenant_automatic", "target": "acme", "mode": "automatic" }),
    )
    .await;
}

#[laravel::test(app = mixed_app)]
async fn records_are_keyed_by_uuid_v7(app: Application) {
    migrate(&app).await;
    app.command("operations:process").await.assert_successful();

    let ids = app
        .scope(async || {
            laravel::db::table("globex_one_time_operations")
                .order_by(laravel::db::col("name").asc())
                .pluck::<laravel::str::Uuid>("id")
                .await
        })
        .await
        .unwrap();

    assert_eq!(ids.len(), 2);
    assert!(ids.iter().all(|id| id.get_version_num() == 7), "{ids:?}");
    assert_ne!(ids[0], ids[1]);
}

#[laravel::test(app = mixed_app)]
async fn a_second_deploy_run_does_not_repeat_what_already_ran(app: Application) {
    migrate(&app).await;
    app.command("operations:process").await.assert_successful();
    ran(&app).await;

    app.command("operations:process").await.assert_successful();

    assert_eq!(ran(&app).await, Vec::<String>::new());
}

#[laravel::test(app = mixed_app)]
async fn tenants_restrict_which_tenants_a_deploy_run_visits(app: Application) {
    migrate(&app).await;

    app.command("operations:process --tenants=acme")
        .await
        .assert_successful();

    assert_eq!(
        ran(&app).await,
        ["central_automatic@central", "tenant_automatic@acme"]
    );
    assert_eq!(processed_in(&app, "globex").await, Vec::<String>::new());
}

#[laravel::test(app = mixed_app)]
async fn pretend_lists_the_pending_operations_without_running_or_recording_them(app: Application) {
    migrate(&app).await;

    app.command("operations:process --pretend")
        .await
        .assert_successful()
        .assert_output_contains("WOULD RUN");

    assert_eq!(ran(&app).await, Vec::<String>::new());
    assert_eq!(processed_in(&app, "acme").await, Vec::<String>::new());
}

#[laravel::test(app = mixed_app)]
async fn a_manual_tenant_operation_refuses_to_run_without_naming_its_tenants(app: Application) {
    migrate(&app).await;

    app.command("operations:process 2099_01_01_000004_tenant_manual --force")
        .await
        .assert_failed()
        .assert_error_output_contains("is manual: name its tenants with --tenants");

    assert_eq!(ran(&app).await, Vec::<String>::new());
}

#[laravel::test(app = mixed_app)]
async fn a_manual_tenant_operation_runs_only_on_the_named_tenants_once_forced(app: Application) {
    migrate(&app).await;

    app.command("operations:process 2099_01_01_000004_tenant_manual --tenants=acme --force")
        .await
        .assert_successful();

    assert_eq!(ran(&app).await, ["tenant_manual@acme"]);
    assert_eq!(
        processed_in(&app, "acme").await,
        ["2099_01_01_000004_tenant_manual"]
    );
    assert_eq!(processed_in(&app, "globex").await, Vec::<String>::new());
}

#[laravel::test(app = mixed_app)]
async fn a_manual_operation_asks_for_confirmation(app: Application) {
    migrate(&app).await;

    app.command("operations:process 2099_01_01_000005_central_manual")
        .expects_confirmation(
            "Run manual operation 2099_01_01_000005_central_manual on: central?",
            false,
        )
        .await
        .assert_successful()
        .assert_error_output_contains("Operation not run.");
    assert_eq!(ran(&app).await, Vec::<String>::new());

    app.command("operations:process 2099_01_01_000005_central_manual")
        .expects_confirmation(
            "Run manual operation 2099_01_01_000005_central_manual on: central?",
            true,
        )
        .await
        .assert_successful();
    assert_eq!(ran(&app).await, ["central_manual@central"]);
    app.assert_database_has(
        "one_time_operations",
        json!({ "name": "2099_01_01_000005_central_manual", "mode": "manual" }),
    )
    .await;
}

#[laravel::test(app = mixed_app)]
async fn a_processed_operation_is_only_run_again_with_rerun(app: Application) {
    migrate(&app).await;
    app.command("operations:process").await.assert_successful();
    ran(&app).await;

    app.command("operations:process database/operations/2099_01_01_000002_tenant_automatic.rs --tenants=acme")
        .await
        .assert_successful()
        .assert_output_contains("ALREADY PROCESSED");
    assert_eq!(ran(&app).await, Vec::<String>::new());

    app.command("operations:process 2099_01_01_000002_tenant_automatic --tenants=acme --rerun")
        .await
        .assert_successful();
    assert_eq!(ran(&app).await, ["tenant_automatic@acme"]);
    assert_eq!(
        processed_in(&app, "acme").await,
        ["2099_01_01_000002_tenant_automatic"]
    );
}

#[laravel::test(app = mixed_app)]
async fn a_named_operation_is_refused_for_a_tenant_it_does_not_target(app: Application) {
    migrate(&app).await;

    app.command("operations:process 2099_01_01_000003_globex_only_automatic --tenants=acme")
        .await
        .assert_failed()
        .assert_error_output_contains("does not apply to tenant(s): acme");

    assert_eq!(ran(&app).await, Vec::<String>::new());
}

#[laravel::test(app = mixed_app)]
async fn a_central_operation_is_refused_when_tenants_are_named(app: Application) {
    migrate(&app).await;

    app.command("operations:process 2099_01_01_000001_central_automatic --tenants=acme")
        .await
        .assert_failed()
        .assert_error_output_contains("runs centrally and takes no --tenants");
}

#[laravel::test(app = mixed_app)]
async fn an_unknown_tenant_or_operation_is_refused_before_anything_runs(app: Application) {
    migrate(&app).await;

    app.command("operations:process --tenants=initech")
        .await
        .assert_failed()
        .assert_error_output_contains("Unknown tenant(s): initech.");
    app.command("operations:process no_such_operation")
        .await
        .assert_failed()
        .assert_error_output_contains("Operation \"no_such_operation\" does not exist.");

    assert_eq!(ran(&app).await, Vec::<String>::new());
}

#[laravel::test(app = mixed_app)]
async fn an_empty_tenants_option_is_refused_instead_of_targeting_every_tenant(app: Application) {
    migrate(&app).await;

    app.command("operations:process 2099_01_01_000002_tenant_automatic --tenants= --rerun")
        .await
        .assert_failed()
        .assert_error_output_contains("--tenants needs a tenant key");
    app.command("operations:status --tenants=")
        .await
        .assert_failed()
        .assert_error_output_contains("--tenants needs a tenant key");

    assert_eq!(ran(&app).await, Vec::<String>::new());
}

#[laravel::test(app = failing_app)]
async fn a_failing_operation_is_rolled_back_unrecorded_and_stops_the_operations_after_it_on_that_target(
    app: Application,
) {
    migrate(&app).await;

    app.command("operations:process --tenants=acme")
        .await
        .assert_failed()
        .assert_error_output_contains("Operation exploded.");

    assert_eq!(ran(&app).await, ["tenant_failing@acme"]);
    assert_eq!(processed_in(&app, "acme").await, Vec::<String>::new());
    app.assert_database_empty("widgets").await;
}

#[laravel::test(app = failing_app)]
async fn a_failure_in_one_tenant_does_not_stop_the_other_tenants(app: Application) {
    migrate(&app).await;

    app.command("operations:process").await.assert_failed();

    assert_eq!(
        ran(&app).await,
        ["tenant_failing@acme", "tenant_failing@globex"]
    );
}

#[laravel::test(app = business_duplicate_app)]
async fn a_unique_violation_raised_by_the_operation_itself_fails_the_run(app: Application) {
    migrate(&app).await;

    app.command("operations:process --tenants=acme")
        .await
        .assert_failed()
        .assert_output_missing("ALREADY PROCESSED");

    assert_eq!(ran(&app).await, ["business_duplicate@acme"]);
    assert_eq!(processed_in(&app, "acme").await, Vec::<String>::new());
}

#[laravel::test(app = mixed_app)]
async fn a_run_that_finds_the_operation_already_recorded_does_not_process_it_again(
    app: Application,
) {
    migrate(&app).await;
    let operations = app.resolve::<Operations>().await;
    let operation = operations
        .find("2099_01_01_000002_tenant_automatic")
        .unwrap()
        .clone();

    let outcomes = app
        .scope(async || {
            let targets = operations.target_resolver();
            let acme = Target::tenant("acme");
            let log = OperationLog::new(targets, &acme, "one_time_operations");
            Ok::<_, laravel::Error>([
                laravel_operations::run(&operation, &log, &acme, false).await?,
                laravel_operations::run(&operation, &log, &acme, false).await?,
                laravel_operations::run(&operation, &log, &acme, true).await?,
            ])
        })
        .await
        .unwrap();

    assert_eq!(outcomes, [true, false, true]);
    assert_eq!(
        ran(&app).await,
        ["tenant_automatic@acme", "tenant_automatic@acme"]
    );
}

#[laravel::test(app = mixed_app)]
async fn the_run_fails_instead_of_succeeding_when_another_run_holds_the_lock(app: Application) {
    migrate(&app).await;
    let lock = app
        .scope(async || {
            let lock = laravel::cache::lock(ISOLATION_LOCK, 60.seconds())?;
            assert!(lock.acquire().await?);
            Ok::<_, laravel::Error>(lock)
        })
        .await
        .unwrap();

    app.command("operations:process --isolated")
        .await
        .assert_failed()
        .assert_error_output_contains("Another operations:process run is in progress");
    assert_eq!(ran(&app).await, Vec::<String>::new());

    app.scope(async || lock.release().await).await.unwrap();
    app.command("operations:process --isolated")
        .await
        .assert_successful();
    assert_eq!(ran(&app).await.len(), 4);
}

#[laravel::test(app = before_tenants_app)]
async fn an_operation_written_before_a_tenant_was_created_is_skipped_unless_the_tenant_is_named(
    app: Application,
) {
    migrate(&app).await;

    app.command("operations:process").await.assert_successful();
    assert_eq!(ran(&app).await, Vec::<String>::new());

    app.command("operations:process 2000_01_01_000001_older_than_tenants --tenants=acme")
        .await
        .assert_successful();
    assert_eq!(ran(&app).await, ["older_than_tenants@acme"]);
}

#[laravel::test(app = mixed_app)]
async fn a_target_without_its_tracking_table_is_skipped_with_a_warning(app: Application) {
    app.command("operations:process")
        .await
        .assert_successful()
        .assert_error_output_contains("Central tracking table is missing")
        .assert_error_output_contains("Tenant acme has no tracking table");

    assert_eq!(ran(&app).await, Vec::<String>::new());
}

#[laravel::test(app = single_app)]
async fn without_tenants_every_automatic_operation_runs_once_in_the_application_database(
    app: Application,
) {
    migrate(&app).await;

    app.command("operations:process").await.assert_successful();

    assert_eq!(
        ran(&app).await,
        ["central_automatic@central", "tenant_automatic@central"]
    );
}

#[laravel::test(app = single_app)]
async fn without_tenants_a_tenant_scoped_manual_operation_runs_by_name_without_tenants(
    app: Application,
) {
    migrate(&app).await;

    app.command("operations:process 2099_01_01_000004_tenant_manual --force")
        .await
        .assert_successful();

    assert_eq!(
        processed_in(&app, "central").await,
        ["2099_01_01_000004_tenant_manual"]
    );
}

#[laravel::test(app = single_app)]
async fn without_tenants_naming_tenants_is_refused(app: Application) {
    migrate(&app).await;

    app.command("operations:process --tenants=acme")
        .await
        .assert_failed()
        .assert_error_output_contains("Unknown tenant(s): acme.");
}

#[laravel::test(app = memory_cache_app)]
async fn isolated_refuses_a_cache_store_each_process_keeps_on_its_own(app: Application) {
    migrate(&app).await;

    app.command("operations:process --isolated")
        .await
        .assert_failed()
        .assert_error_output_contains(
            "needs a cache store shared by every process; \"memory\" keeps its locks in \"memory\"",
        );

    assert_eq!(ran(&app).await, Vec::<String>::new());
}

#[laravel::test(app = central_failing_app)]
async fn a_central_failure_skips_every_tenant(app: Application) {
    migrate(&app).await;

    app.command("operations:process")
        .await
        .assert_failed()
        .assert_error_output_contains("Central exploded.")
        .assert_error_output_contains("Central operations failed; tenant operations were not run.");

    assert_eq!(ran(&app).await, ["central_failing@central"]);
    assert_eq!(processed_in(&app, "central").await, Vec::<String>::new());
    assert_eq!(processed_in(&app, "acme").await, Vec::<String>::new());
    assert_eq!(processed_in(&app, "globex").await, Vec::<String>::new());
}

#[laravel::test(app = broken_acme_app)]
async fn a_tenant_that_cannot_be_entered_fails_the_run_but_not_the_other_tenants(app: Application) {
    migrate(&app).await;

    app.command("operations:process")
        .await
        .assert_failed()
        .assert_error_output_contains("Tenant acme failed: acme's database is unreachable");

    assert_eq!(
        ran(&app).await,
        [
            "central_automatic@central",
            "tenant_automatic@globex",
            "globex_only_automatic@globex",
        ]
    );
    assert_eq!(
        processed_in(&app, "globex").await,
        [
            "2099_01_01_000002_tenant_automatic",
            "2099_01_01_000003_globex_only_automatic"
        ]
    );

    app.command("operations:process 2099_01_01_000002_tenant_automatic --rerun")
        .await
        .assert_failed()
        .assert_error_output_contains("Tenant acme failed");
    assert_eq!(ran(&app).await, ["tenant_automatic@globex"]);
}

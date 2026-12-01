//! `operations:status` and `operations:make`.

mod support;

use laravel::testing::prelude::*;
use support::*;

#[laravel::test(app = sqlite)]
async fn the_status_report_shows_each_target_with_what_is_pending(app: Application) {
    migrate(&app).await;
    app.command("operations:process").await.assert_successful();

    let result = app
        .command("operations:status --tenants=acme --pending")
        .await;
    result.assert_successful();
    let rows: Vec<Vec<&str>> = result
        .output()
        .lines()
        .filter(|line| line.contains("2099_"))
        .map(|line| {
            line.split_whitespace()
                .filter(|cell| cell.chars().any(char::is_alphanumeric))
                .collect()
        })
        .collect();
    assert_eq!(
        rows,
        [
            [
                "2099_01_01_000005_central_manual",
                "manual",
                "central",
                "pending"
            ],
            [
                "2099_01_01_000004_tenant_manual",
                "manual",
                "acme",
                "pending"
            ],
        ]
    );
}

#[laravel::test(app = sqlite)]
async fn the_status_report_shows_when_each_operation_ran(app: Application) {
    migrate(&app).await;
    app.command("operations:process --tenants=globex")
        .await
        .assert_successful();

    app.command("operations:status")
        .await
        .assert_successful()
        .assert_output_contains("2099_01_01_000003_globex_only_automatic")
        .assert_output_contains("processed ")
        .assert_output_contains("pending");
}

#[laravel::test(app = sqlite_single)]
async fn the_status_report_says_when_nothing_is_pending(app: Application) {
    migrate(&app).await;
    app.command("operations:process").await.assert_successful();
    app.command("operations:process 2099_01_01_000004_tenant_manual --force")
        .await
        .assert_successful();
    app.command("operations:process 2099_01_01_000005_central_manual --force")
        .await
        .assert_successful();

    app.command("operations:status --pending")
        .await
        .assert_successful()
        .assert_error_output_contains("No pending operations.");
}

fn app_in(directory: &std::path::Path) -> Application {
    Application::configure()
        .for_testing(directory)
        .with_providers(|providers| {
            providers.add(laravel_operations::service_provider(
                laravel_operations::Operations::new(),
            ));
        })
        .create()
}

#[laravel::test]
async fn make_writes_a_timestamped_operation_from_the_stub_and_registers_it() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(directory.path().join("src")).unwrap();
    std::fs::write(
        directory.path().join("src/operations.rs"),
        "pub fn all() -> laravel_operations::Operations {\n    laravel_operations::operations!(\"database/operations\" => [\n        // operations:make\n    ])\n}\n",
    )
    .unwrap();
    let app = app_in(directory.path());

    let result = app.command("operations:make GrantExportPermission").await;
    result
        .assert_successful()
        .assert_error_output_contains("_grant_export_permission] created.");

    let files: Vec<_> = std::fs::read_dir(directory.path().join("database/operations"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(files.len(), 1);
    let file = &files[0];
    assert!(file.ends_with("_grant_export_permission.rs"), "{file}");
    assert_eq!(
        file.len(),
        "2026_12_01_000000_grant_export_permission.rs".len()
    );
    let contents =
        std::fs::read_to_string(directory.path().join("database/operations").join(file)).unwrap();
    assert!(contents.contains("impl Operation for GrantExportPermission"));
    assert!(contents.contains("pub fn operation() -> GrantExportPermission"));

    let registry = std::fs::read_to_string(directory.path().join("src/operations.rs")).unwrap();
    let name = file.trim_end_matches(".rs");
    assert!(
        registry.contains(&format!("        \"{name}\",\n        // operations:make")),
        "{registry}"
    );
}

#[laravel::test]
async fn make_uses_a_published_stub_and_warns_without_a_registry() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(directory.path().join("stubs")).unwrap();
    std::fs::write(
        directory.path().join("stubs/operation.stub"),
        "// custom {{ struct }}\n",
    )
    .unwrap();
    let app = app_in(directory.path());

    app.command("operations:make backfill-totals")
        .await
        .assert_successful()
        .assert_error_output_contains("to the operations! list");

    let file = std::fs::read_dir(directory.path().join("database/operations"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(
        std::fs::read_to_string(file).unwrap(),
        "// custom BackfillTotals\n"
    );
}

#[laravel::test]
async fn make_refuses_a_name_without_letters() {
    let directory = tempfile::tempdir().unwrap();
    let app = app_in(directory.path());

    app.command("operations:make '!!'")
        .await
        .assert_failed()
        .assert_error_output_contains("has no letters or digits");
}

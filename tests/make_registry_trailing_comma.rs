//! `operations:make` with a registry list whose last entry has no trailing comma.

use laravel::testing::prelude::*;

#[laravel::test]
async fn make_separates_the_new_entry_from_a_last_entry_without_comma() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(directory.path().join("src")).unwrap();
    std::fs::write(
        directory.path().join("src/operations.rs"),
        "pub fn all() -> laravel_operations::Operations {\n    laravel_operations::operations!(\"ops\" => [\n        \"2026_01_01_000000_first\"\n        // operations:make\n    ])\n}\n",
    )
    .unwrap();
    let app = Application::configure()
        .for_testing(directory.path())
        .with_providers(|providers| {
            providers.add(laravel_operations::service_provider(
                laravel_operations::Operations::new(),
            ));
        })
        .create();

    app.command("operations:make backfill")
        .await
        .assert_successful();

    let registry = std::fs::read_to_string(directory.path().join("src/operations.rs")).unwrap();
    let after_first = registry
        .split("\"2026_01_01_000000_first\"")
        .nth(1)
        .unwrap()
        .trim_start();
    assert!(
        after_first.starts_with(','),
        "the previous entry is left without a comma:\n{registry}"
    );
}

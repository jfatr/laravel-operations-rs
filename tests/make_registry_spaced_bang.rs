//! `operations:make` with whitespace between `operations` and `!` in the registry.

use laravel::testing::prelude::*;

#[laravel::test]
async fn make_reads_a_list_written_with_a_space_before_the_bang() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(directory.path().join("src")).unwrap();
    std::fs::write(
        directory.path().join("src/operations.rs"),
        "pub fn all() -> laravel_operations::Operations {\n    laravel_operations::operations !(\"ops\" => [\n        // operations:make\n    ])\n}\n",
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

    assert!(
        directory.path().join("ops").exists(),
        "the operation was not written to the list's directory"
    );
    let registry = std::fs::read_to_string(directory.path().join("src/operations.rs")).unwrap();
    assert!(
        registry.contains("_backfill\","),
        "not registered:\n{registry}"
    );
}

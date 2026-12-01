//! `operations:make` with a comment inside the registry's list that mentions `operations!`.

use laravel::testing::prelude::*;

#[laravel::test]
async fn make_registers_in_a_list_whose_comment_mentions_the_macro() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(directory.path().join("src")).unwrap();
    std::fs::write(
        directory.path().join("src/operations.rs"),
        "pub fn all() -> laravel_operations::Operations {\n    laravel_operations::operations!(\"ops\" => [\n        // This list feeds operations!\n        // operations:make\n    ])\n}\n",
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
        directory.path().join("ops").is_dir(),
        "the operation was written outside the directory the registry compiles"
    );
    let registry = std::fs::read_to_string(directory.path().join("src/operations.rs")).unwrap();
    assert!(
        registry.contains("_backfill\","),
        "the operation was not added to the list:\n{registry}"
    );
}

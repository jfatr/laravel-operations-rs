//! `operations:make` with a registry list whose marker sits between an entry and its leading comma.

use laravel::testing::prelude::*;

#[laravel::test]
async fn make_leaves_a_list_it_cannot_extend_safely_untouched() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(directory.path().join("src")).unwrap();
    std::fs::write(
        directory.path().join("src/operations.rs"),
        "pub fn all() -> laravel_operations::Operations {\n    laravel_operations::operations!(\"ops\" => [\n        \"2026_01_01_000000_first\"\n        // operations:make\n        , \"2026_01_02_000000_second\"\n    ])\n}\n",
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

    let before = std::fs::read_to_string(directory.path().join("src/operations.rs")).unwrap();

    // make can't extend this layout without breaking it, so it leaves the registry alone and
    // asks for the entry to be added by hand.
    app.command("operations:make backfill")
        .await
        .assert_successful()
        .assert_error_output_contains("can't be extended safely");

    let registry = std::fs::read_to_string(directory.path().join("src/operations.rs")).unwrap();
    assert_eq!(registry, before);
    assert!(directory.path().join("ops").is_dir());
}

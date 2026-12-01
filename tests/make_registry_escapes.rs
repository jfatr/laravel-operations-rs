//! `operations:make` with a registry directory literal that uses a Rust escape.

use laravel::testing::prelude::*;

#[laravel::test]
async fn make_refuses_a_registry_directory_written_with_escapes() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(directory.path().join("src")).unwrap();
    std::fs::write(
        directory.path().join("src/operations.rs"),
        "pub fn all() -> laravel_operations::Operations {\n    laravel_operations::operations!(\"ops\\x2fbackfills\" => [\n        // operations:make\n    ])\n}\n",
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

    // `concat!` would include `ops/backfills`; rather than guess at Rust's escapes, make refuses
    // before writing anything.
    app.command("operations:make backfill")
        .await
        .assert_failed()
        .assert_error_output_contains("as a plain string, without escapes");

    assert!(!directory.path().join("ops").exists());
    assert!(!directory.path().join("database").exists());
}

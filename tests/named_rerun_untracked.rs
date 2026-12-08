//! A named asynchronous rerun on a target without a tracking table pushes nothing.

mod support;

use laravel::testing::prelude::*;
use support::*;

#[laravel::test(app = sqlite_parity_sync_queue)]
async fn a_named_rerun_without_a_tracking_table_pushes_nothing(app: Application) {
    app.command("operations:process 2099_01_01_000003_reports_async --rerun")
        .await
        .assert_failed();

    assert_eq!(ran(&app).await, Vec::<String>::new());
}

//! An empty `--queue` is no queue, as PHP's `if ($this->queue)`: the operation's queue applies.

mod support;

use laravel::queue;
use laravel::testing::prelude::*;
use laravel_operations::ProcessOperationJob;
use support::*;

#[laravel::test(app = sqlite_parity)]
async fn an_empty_queue_option_keeps_the_operations_queue(app: Application) {
    migrate(&app).await;
    let queue = app.scope(async || queue::fake()).await;

    app.command("operations:process --tag=reports --queue=")
        .await
        .assert_successful();

    queue.assert_pushed_where::<ProcessOperationJob>(|job| job.queue() == "reports");
}

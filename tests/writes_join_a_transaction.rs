//! laravel-rust runs a write again when the connection is lost while it runs, unless the write is
//! in a transaction. Repeated, a claim that did commit would find nothing to claim and its run
//! would be lost, so every write to a tracking table must join a transaction.

mod support;

use laravel::db;
use laravel::testing::prelude::*;
use std::sync::{Arc, Mutex};
use support::*;

const REPORTS: &str = "2099_01_01_000003_reports_async";

/// The writes to the tracking table from now on: the statement's verb, and whether it joined a
/// transaction.
#[derive(Clone, Default)]
struct TrackingWrites(Arc<Mutex<Vec<(String, bool)>>>);

impl TrackingWrites {
    async fn listen(app: &Application) -> Self {
        let writes = Self::default();
        let heard = writes.clone();
        app.scope(async move || {
            db::listen(move |query| {
                if !query.read && query.sql.contains("one_time_operations") {
                    let verb = query.sql.split_whitespace().next().unwrap_or_default();
                    heard
                        .0
                        .lock()
                        .unwrap()
                        .push((verb.to_lowercase(), query.joined_transaction));
                }
            });
        })
        .await;
        writes
    }

    /// The verbs written since the last call, checking that each write joined a transaction.
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap())
            .into_iter()
            .map(|(verb, joined)| {
                assert!(joined, "an {verb} ran outside a transaction");
                verb
            })
            .collect()
    }
}

#[laravel::test(app = sqlite_parity_sync_queue)]
async fn a_synchronous_run_and_a_rerun_write_in_a_transaction(app: Application) {
    migrate(&app).await;
    let writes = TrackingWrites::listen(&app).await;

    app.command(&format!("operations:process {REPORTS} --sync"))
        .await
        .assert_successful();
    assert_eq!(writes.take(), ["insert"]);

    app.command(&format!("operations:process {REPORTS} --sync --rerun"))
        .await
        .assert_successful();
    assert_eq!(writes.take(), ["update"]);
}

#[laravel::test(app = sqlite_parity_sync_queue)]
async fn a_queued_run_is_recorded_and_claimed_in_transactions(app: Application) {
    migrate(&app).await;
    let writes = TrackingWrites::listen(&app).await;

    app.command(&format!("operations:process {REPORTS}"))
        .await
        .assert_successful();

    assert_eq!(writes.take(), ["insert", "update"]);
    assert_eq!(ran(&app).await, ["reports_async@central"]);
}

#[laravel::test(app = sqlite_parity)]
async fn taking_over_a_queued_run_claims_it_in_a_transaction(app: Application) {
    migrate(&app).await;
    let fake = app.scope(async || laravel::queue::fake()).await;
    app.command(&format!("operations:process {REPORTS}"))
        .await
        .assert_successful();
    drop(fake);
    let writes = TrackingWrites::listen(&app).await;

    app.command(&format!("operations:process {REPORTS} --sync"))
        .await
        .assert_successful();

    assert_eq!(writes.take(), ["update"]);
    assert_eq!(ran(&app).await, ["reports_async@central"]);
}

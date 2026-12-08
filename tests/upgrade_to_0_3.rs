//! `upgrade_to_0_3` brings a 0.2 tracking table up to 0.3, on the migration's own transaction, and
//! replays safely: on a fresh database, a second time, or with queued runs waiting.

mod support;

use laravel::config::database::ConnectionConfig;
use laravel::db::{self, AnyTransaction};
use laravel::testing::prelude::*;
use support::*;

const TABLE: &str = "upgraded_one_time_operations";

/// A tracking table as 0.2 created it, with one recorded run.
async fn create_0_2_table(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create(TABLE, |table| {
            table.uuid("id").primary();
            table.string("name");
            table.string("target");
            table.string("mode");
            table.timestamp("processed_at");
            table.unique(["name", "target"]);
        })
        .await?;
    tx.query("INSERT INTO upgraded_one_time_operations (id, name, target, mode, processed_at) VALUES ('0193f9a0-0000-7000-8000-000000000001', 'old', 'central', 'automatic', '2026-01-01 00:00:00')")
        .statement()
        .await?;
    Ok(())
}

/// Each row's name, `run_id` and whether it completed, on the given connection.
async fn rows(connection: Option<&str>) -> Vec<(String, Option<String>, bool)> {
    let builder = match connection {
        Some(name) => db::connection(name).unwrap().table(TABLE),
        None => db::table(TABLE),
    };
    let rows: Vec<(String, Option<String>, Option<laravel::time::Timestamp>)> = builder
        .select(["name", "run_id", "completed_at"])
        .order_by(db::col("name").asc())
        .get()
        .await
        .unwrap();
    rows.into_iter()
        .map(|(name, run_id, completed_at)| (name, run_id, completed_at.is_some()))
        .collect()
}

#[laravel::test(app = sqlite_parity)]
async fn the_upgrade_replays_after_the_create_migration_on_a_fresh_database(app: Application) {
    let replayed = app
        .scope(async || {
            let mut tx = db::begin().await?;
            laravel_operations::migrate(&mut tx, TABLE).await?;
            tx.commit().await?;
            let mut tx = db::begin().await?;
            laravel_operations::upgrade_to_0_3(&mut tx, TABLE).await?;
            tx.commit().await?;
            Ok::<_, laravel::Error>(())
        })
        .await;

    assert!(replayed.is_ok(), "{replayed:?}");
}

#[laravel::test(app = sqlite_parity)]
async fn the_upgrade_completes_0_2_runs_and_leaves_queued_runs_waiting(app: Application) {
    let upgraded = app
        .scope(async || {
            let mut tx = db::begin().await?;
            create_0_2_table(&mut tx).await?;
            laravel_operations::upgrade_to_0_3(&mut tx, TABLE).await?;
            tx.query("INSERT INTO upgraded_one_time_operations (id, name, target, mode, processed_at, run_id) VALUES ('0193f9a0-0000-7000-8000-000000000002', 'queued', 'central', 'automatic', '2026-12-08 00:00:00', 'run-1')")
                .statement()
                .await?;
            // Replayed on a 0.3 table holding a queued run.
            laravel_operations::upgrade_to_0_3(&mut tx, TABLE).await?;
            tx.commit().await?;
            Ok::<_, laravel::Error>(rows(None).await)
        })
        .await
        .unwrap();

    assert_eq!(
        upgraded,
        [
            ("old".to_owned(), None, true),
            ("queued".to_owned(), Some("run-1".to_owned()), false),
        ]
    );
}

fn sqlite_parity_with_a_second_database() -> Application {
    let directory = tempfile::tempdir().unwrap().keep();
    let url = format!(
        "sqlite://{}?mode=rwc",
        directory.join("second.sqlite").display()
    );
    configured(parity_operations(), &[], move |config| {
        config
            .database
            .connections
            .insert("second".to_owned(), ConnectionConfig::new(url.clone()));
    })
}

#[laravel::test(app = sqlite_parity_with_a_second_database)]
async fn the_upgrade_runs_every_statement_on_the_migrations_connection(app: Application) {
    let upgraded = app
        .scope(async || {
            let mut tx = db::connection("second")?.begin().await?;
            create_0_2_table(&mut tx).await?;
            laravel_operations::upgrade_to_0_3(&mut tx, TABLE).await?;
            tx.commit().await?;
            Ok::<_, laravel::Error>(rows(Some("second")).await)
        })
        .await
        .unwrap();

    assert_eq!(upgraded, [("old".to_owned(), None, true)]);
}

#[laravel::test(app = sqlite_parity)]
async fn an_upgraded_table_reads_its_0_2_runs_as_processed(app: Application) {
    migrate(&app).await;
    app.scope(async || {
        let mut tx = db::begin().await?;
        tx.schema().drop("one_time_operations").await?;
        tx.schema()
            .create("one_time_operations", |table| {
                table.uuid("id").primary();
                table.string("name");
                table.string("target");
                table.string("mode");
                table.timestamp("processed_at");
                table.unique(["name", "target"]);
            })
            .await?;
        tx.query("INSERT INTO one_time_operations (id, name, target, mode, processed_at) VALUES ('0193f9a0-0000-7000-8000-000000000003', '2099_01_01_000003_reports_async', 'central', 'automatic', '2026-01-01 00:00:00')")
            .statement()
            .await?;
        laravel_operations::upgrade_to_0_3(&mut tx, "one_time_operations").await?;
        tx.commit().await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();

    app.command("operations:process --tag=reports")
        .await
        .assert_successful()
        .assert_output_missing("DISPATCHED");
}

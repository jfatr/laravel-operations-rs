//! The tracking table: which operation ran on which target, and when.

use crate::{Mode, OperationTargets, Target};
use laravel::db::{self, Transaction, Values, col};
use laravel::time::Timestamp;
use std::collections::HashMap;

/// Create the tracking table in a migration, as PHP's published migration does.
///
/// ```ignore
/// // database/migrations/2026_12_01_000000_create_one_time_operations_table.rs
/// pub async fn migrate(tx: &mut laravel::db::Transaction<'_>) -> laravel::Result<()> {
///     laravel_operations::migrate(tx, "one_time_operations").await
/// }
/// ```
///
/// Each row records one operation on one target (`central` or a tenant key), so a single
/// database shared by every tenant (`tenant_id` tenancy) keeps one table. With a table per tenant
/// schema, run the same migration there. `completed_at` stays empty while a queued run's job has
/// not completed; `run_id` names that run, which its job claims.
///
/// # Errors
///
/// Fails when the table can't be created.
pub async fn migrate(tx: &mut Transaction<'_>, table: &str) -> laravel::Result<()> {
    tx.schema()
        .create(table, |table| {
            table.uuid("id").primary();
            table.string("name");
            table.string("target");
            table.string("mode");
            table.timestamp("processed_at");
            table.string("run_id").nullable();
            table.timestamp("completed_at").nullable();
            table.unique(["name", "target"]);
        })
        .await
}

/// Bring a tracking table created by version 0.2 up to 0.3, in a migration of its own: add the
/// `run_id` and `completed_at` columns where they are missing, and mark every run recorded before
/// 0.3 (no `run_id`) completed. Every statement runs on `tx`, so it works on any connection the
/// migration runs on. It is safe to replay: on a table [`migrate`] created with the columns, or
/// a second time, it changes nothing, and a queued run still waiting for its job stays waiting.
///
/// ```ignore
/// // database/migrations/2026_12_08_000000_upgrade_one_time_operations_table.rs
/// pub async fn migrate(tx: &mut laravel::db::Transaction<'_>) -> laravel::Result<()> {
///     laravel_operations::upgrade_to_0_3(tx, "one_time_operations").await
/// }
/// ```
///
/// # Errors
///
/// Fails when the table can't be inspected, altered or updated.
pub async fn upgrade_to_0_3(tx: &mut Transaction<'_>, table: &str) -> laravel::Result<()> {
    let has_run_id = tx.schema().has_column(table, "run_id").await?;
    let has_completed_at = tx.schema().has_column(table, "completed_at").await?;
    if !has_run_id || !has_completed_at {
        tx.schema()
            .alter(table, |blueprint| {
                if !has_run_id {
                    blueprint.string("run_id").nullable();
                }
                if !has_completed_at {
                    blueprint.timestamp("completed_at").nullable();
                }
            })
            .await?;
    }
    let sql = format!(
        "UPDATE {} SET completed_at = processed_at WHERE completed_at IS NULL AND run_id IS NULL",
        quote_table(tx.driver(), table)
    );
    tx.query(db::AssertSqlSafe(sql)).statement().await?;
    Ok(())
}

/// Quote a table name, each dot-separated part on its own, as laravel-rust's query builder does:
/// backticks on SQLite, MySQL and MariaDB, double quotes on PostgreSQL, doubling any quote
/// character inside a part.
fn quote_table(driver: db::Driver, table: &str) -> String {
    let quote = if matches!(driver, db::Driver::Postgres) {
        '"'
    } else {
        '`'
    };
    table
        .split('.')
        .map(|part| {
            let mut quoted = String::with_capacity(part.len() + 2);
            quoted.push(quote);
            for c in part.chars() {
                if c == quote {
                    quoted.push(quote);
                }
                quoted.push(c);
            }
            quoted.push(quote);
            quoted
        })
        .collect::<Vec<_>>()
        .join(".")
}

/// One operation's record on a target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// When it was recorded.
    pub processed_at: Timestamp,
    /// When its work completed; `None` while a queued run's job has not completed.
    pub completed_at: Option<Timestamp>,
    /// The queued run its job claims, if it was queued.
    pub run_id: Option<String>,
}

impl Record {
    /// The run still waiting for its job: its `run_id`, while the work hasn't completed.
    #[must_use]
    pub fn queued_run(&self) -> Option<&str> {
        if self.completed_at.is_some() {
            return None;
        }
        self.run_id.as_deref()
    }
}

/// Reads and writes a target's records in its tracking table. Call its methods inside the
/// target's context ([`OperationTargets::run`]).
#[derive(Debug, Clone)]
pub struct OperationLog {
    table: String,
}

impl OperationLog {
    /// The log of `target`, in the table `targets` names for it.
    #[must_use]
    pub fn new(targets: &dyn OperationTargets, target: &Target, table: &str) -> Self {
        Self {
            table: targets.tracking_table(target, table),
        }
    }

    /// The tracking table's name, qualified as the targets asked.
    #[must_use]
    pub fn table(&self) -> &str {
        &self.table
    }

    /// Whether the tracking table exists.
    ///
    /// # Errors
    ///
    /// Fails when the database can't be inspected.
    pub async fn is_tracked(&self) -> laravel::Result<bool> {
        db::default_connection()?
            .schema()
            .has_table(self.table.clone())
            .await
    }

    /// The target's records, keyed by operation name.
    ///
    /// # Errors
    ///
    /// Fails when the query fails.
    pub async fn processed(&self, target: &Target) -> laravel::Result<HashMap<String, Record>> {
        let rows: Vec<(String, Timestamp, Option<Timestamp>, Option<String>)> =
            db::table(self.table.as_str())
                .select(["name", "processed_at", "completed_at", "run_id"])
                .filter(col("target").eq(target.key().to_owned()))
                .get()
                .await?;
        Ok(rows
            .into_iter()
            .map(|(name, processed_at, completed_at, run_id)| {
                (
                    name,
                    Record {
                        processed_at,
                        completed_at,
                        run_id,
                    },
                )
            })
            .collect())
    }

    /// The operation's record on the target, if any.
    ///
    /// # Errors
    ///
    /// Fails when the query fails.
    pub async fn find(&self, target: &Target, name: &str) -> laravel::Result<Option<Record>> {
        Ok(self.processed(target).await?.remove(name))
    }

    /// Whether the operation ran on the target.
    ///
    /// # Errors
    ///
    /// Fails when the query fails.
    pub async fn has(&self, target: &Target, name: &str) -> laravel::Result<bool> {
        self.records(target, name).exists().await
    }

    /// Record the operation on the target: completed now, or, given the `run_id` of a queued
    /// run, waiting for that run's job. On a rerun an existing record is refreshed instead, which
    /// supersedes a queued run still waiting. Call it in a transaction: outside one, laravel-rust
    /// runs a write again when the connection is lost, and repeating an insert that did commit
    /// fails as if another run had recorded it.
    ///
    /// # Errors
    ///
    /// Fails when the write fails, including with a unique violation when another run recorded
    /// it first and `rerun` is false.
    pub async fn record(
        &self,
        target: &Target,
        name: &str,
        mode: Mode,
        rerun: bool,
        run_id: Option<&str>,
    ) -> laravel::Result<()> {
        let now = laravel::now().timestamp();
        let completed_at = run_id.is_none().then_some(now);
        let run_id = run_id.map(ToOwned::to_owned);
        if rerun && self.has(target, name).await? {
            self.records(target, name)
                .update(
                    Values::new()
                        .set("mode", mode.as_str())
                        .set("processed_at", now)
                        .set("run_id", run_id)
                        .set("completed_at", completed_at),
                )
                .await?;
            return Ok(());
        }
        db::table(self.table.as_str())
            .insert(db::values! {
                id: laravel::str::uuid7(),
                name: name,
                target: target.key(),
                mode: mode.as_str(),
                processed_at: now,
                run_id: run_id,
                completed_at: completed_at,
            })
            .await?;
        Ok(())
    }

    /// Claim the queued run `run_id` of the operation: mark it completed if it still waits.
    /// `false` when it doesn't: its work completed already, or a later run superseded it. Call it
    /// in the transaction that does the work, so the claim and the work commit together. Outside
    /// one, laravel-rust runs a write again when the connection is lost, and repeating a claim that
    /// did commit returns `false`: the run would never happen.
    ///
    /// With `take_over`, the claim also turns the record into a synchronous run's (no `run_id`,
    /// recorded now), for running a queued operation here instead.
    ///
    /// # Errors
    ///
    /// Fails when the write fails.
    pub async fn claim(
        &self,
        target: &Target,
        name: &str,
        run_id: &str,
        take_over: bool,
    ) -> laravel::Result<bool> {
        let now = laravel::now().timestamp();
        let mut values = Values::new().set("completed_at", now);
        if take_over {
            values = values
                .set("processed_at", now)
                .set("run_id", None::<String>);
        }
        let claimed = self
            .records(target, name)
            .filter(col("run_id").eq(run_id.to_owned()))
            .filter(col("completed_at").is_null())
            .update(values)
            .await?;
        Ok(claimed > 0)
    }

    fn records(&self, target: &Target, name: &str) -> db::Builder<()> {
        db::table(self.table.as_str())
            .filter(col("target").eq(target.key().to_owned()))
            .filter(col("name").eq(name.to_owned()))
    }
}

//! The tracking table: which operation ran on which target, and when.

use crate::{Mode, OperationTargets, Target};
use laravel::db::{self, AnyTransaction, Values, col};
use laravel::time::Timestamp;
use std::collections::HashMap;

/// Create the tracking table in a migration, as PHP's published migration does.
///
/// ```ignore
/// // database/migrations/2026_12_01_000000_create_one_time_operations_table.rs
/// pub async fn migrate(tx: &mut laravel::db::AnyTransaction<'_>) -> laravel::Result<()> {
///     laravel_operations::migrate(tx, "one_time_operations").await
/// }
/// ```
///
/// Each row records one operation on one target (`central` or a tenant key), so a single
/// database shared by every tenant (`tenant_id` tenancy) keeps one table. With a table per tenant
/// schema, run the same migration there.
///
/// # Errors
///
/// Fails when the table can't be created.
pub async fn migrate(tx: &mut AnyTransaction<'_>, table: &str) -> laravel::Result<()> {
    tx.schema()
        .create(table, |table| {
            table.uuid("id").primary();
            table.string("name");
            table.string("target");
            table.string("mode");
            table.timestamp("processed_at");
            table.unique(["name", "target"]);
        })
        .await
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

    /// When each operation ran on the target, keyed by operation name.
    ///
    /// # Errors
    ///
    /// Fails when the query fails.
    pub async fn processed(&self, target: &Target) -> laravel::Result<HashMap<String, Timestamp>> {
        let rows: Vec<(String, Timestamp)> = db::table(self.table.as_str())
            .select(["name", "processed_at"])
            .filter(col("target").eq(target.key().to_owned()))
            .get()
            .await?;
        Ok(rows.into_iter().collect())
    }

    /// Whether the operation ran on the target.
    ///
    /// # Errors
    ///
    /// Fails when the query fails.
    pub async fn has(&self, target: &Target, name: &str) -> laravel::Result<bool> {
        self.records(target, name).exists().await
    }

    /// Record the operation on the target. On a rerun an existing record is refreshed instead.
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
    ) -> laravel::Result<()> {
        let now = laravel::now().timestamp();
        if rerun && self.has(target, name).await? {
            self.records(target, name)
                .update(
                    Values::new()
                        .set("mode", mode.as_str())
                        .set("processed_at", now),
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
            })
            .await?;
        Ok(())
    }

    fn records(&self, target: &Target, name: &str) -> db::Builder<()> {
        db::table(self.table.as_str())
            .filter(col("target").eq(target.key().to_owned()))
            .filter(col("name").eq(name.to_owned()))
    }
}

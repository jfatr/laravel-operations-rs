//! Which operations apply where, and running one of them.

use crate::{Mode, OperationLog, Operations, RegisteredOperation, Target};
use laravel::db;

/// Whether the operation targets the target and, unless `ignore_creation_date`, the target existed
/// when the operation was written.
#[must_use]
pub fn applies_to(
    operation: &RegisteredOperation,
    target: &Target,
    ignore_creation_date: bool,
) -> bool {
    if !operation.targets(target) {
        return false;
    }
    if ignore_creation_date || target.is_central() {
        return true;
    }
    match (operation.written_at(), target.creation()) {
        (Some(written_at), Some(created_at)) => {
            created_at.strftime("%Y_%m_%d_%H%M%S").to_string().as_str() <= written_at
        }
        _ => true,
    }
}

/// Operations of the given mode that apply to the target and haven't run there. Call it inside the
/// target's context.
///
/// # Errors
///
/// Fails when the tracking table can't be read.
pub async fn pending<'a>(
    operations: &'a Operations,
    log: &OperationLog,
    target: &Target,
    mode: Mode,
) -> laravel::Result<Vec<&'a RegisteredOperation>> {
    let processed = log.processed(target).await?;
    Ok(operations
        .all()
        .iter()
        .filter(|operation| {
            operation.mode() == mode
                && applies_to(operation, target, false)
                && !processed.contains_key(operation.name())
        })
        .collect())
}

/// Record and run the operation in one transaction, inside the target's context.
///
/// Returns `false` without running it when another run recorded it first and `rerun` wasn't
/// asked for.
///
/// # Errors
///
/// Returns the operation's error, after rolling back its changes and its record.
pub async fn run(
    operation: &RegisteredOperation,
    log: &OperationLog,
    target: &Target,
    rerun: bool,
) -> laravel::Result<bool> {
    db::transaction(async |_| {
        // A savepoint, so a lost race leaves the outer transaction usable on PostgreSQL too.
        let recorded = db::transaction(async |_| {
            log.record(target, operation.name(), operation.mode(), rerun)
                .await
        })
        .await;
        match recorded {
            Ok(()) => {}
            Err(error) if db::is_unique_violation(&error) => return Ok(false),
            Err(error) => return Err(error),
        }
        operation.process(target).await?;
        Ok(true)
    })
    .await
}

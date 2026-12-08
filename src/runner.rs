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
        (Some(written_at), Some(created_at)) => created_at <= written_at,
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

/// An operation `operations:process` has to do on a target: one never recorded there, or one
/// whose queued run is still waiting for its job.
#[derive(Debug, Clone)]
pub struct Due<'a> {
    /// The operation.
    pub operation: &'a RegisteredOperation,
    /// The `run_id` of its queued run still waiting, or `None` when it was never recorded.
    pub queued_run: Option<String>,
}

/// Operations of the given mode that apply to the target and are due there, in name order:
/// [`pending`] ones, and recorded ones whose queued run hasn't completed (its push failed, its job
/// failed, or it is still on the queue). Call it inside the target's context.
///
/// # Errors
///
/// Fails when the tracking table can't be read.
pub async fn due<'a>(
    operations: &'a Operations,
    log: &OperationLog,
    target: &Target,
    mode: Mode,
) -> laravel::Result<Vec<Due<'a>>> {
    let processed = log.processed(target).await?;
    Ok(operations
        .all()
        .iter()
        .filter(|operation| operation.mode() == mode && applies_to(operation, target, false))
        .filter_map(|operation| match processed.get(operation.name()) {
            None => Some(Due {
                operation,
                queued_run: None,
            }),
            Some(record) => record.queued_run().map(|run_id| Due {
                operation,
                queued_run: Some(run_id.to_owned()),
            }),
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
        if !record_once(operation, log, target, rerun, None).await? {
            return Ok(false);
        }
        operation.process(target).await?;
        Ok(true)
    })
    .await
}

/// Run the operation in a transaction without recording it (PHP's `--test`), inside the target's
/// context, so it stays pending.
///
/// # Errors
///
/// Returns the operation's error, after rolling back its changes.
pub async fn run_unrecorded(
    operation: &RegisteredOperation,
    target: &Target,
) -> laravel::Result<()> {
    db::transaction(async |_| operation.process(target).await).await
}

/// Record a queued run of the operation without running it, inside the target's context: what
/// `operations:process` does before it pushes an asynchronous operation's job. The run waits for
/// the job that claims its `run_id`, which this returns.
///
/// Returns `None` when another run recorded it first and `rerun` wasn't asked for.
///
/// # Errors
///
/// Fails when the write fails.
pub async fn record(
    operation: &RegisteredOperation,
    log: &OperationLog,
    target: &Target,
    rerun: bool,
) -> laravel::Result<Option<String>> {
    let run_id = laravel::str::uuid7().to_string();
    db::transaction(async |_| {
        let recorded = record_once(operation, log, target, rerun, Some(&run_id)).await?;
        Ok(recorded.then(|| run_id.clone()))
    })
    .await
}

/// Claim the queued run `run_id` and do the operation's work in one transaction, inside the
/// target's context: what its job does. `false`, without running it, when the run doesn't wait
/// any more (an earlier delivery of the job completed it, or a later run superseded it).
///
/// With `take_over`, the run is done here instead of by its job, and recorded as a synchronous
/// run.
///
/// # Errors
///
/// Returns the operation's error, after rolling back its changes and the claim.
pub async fn run_claimed(
    operation: &RegisteredOperation,
    log: &OperationLog,
    target: &Target,
    run_id: &str,
    take_over: bool,
) -> laravel::Result<bool> {
    db::transaction(async |_| {
        if !log
            .claim(target, operation.name(), run_id, take_over)
            .await?
        {
            return Ok(false);
        }
        operation.process(target).await?;
        Ok(true)
    })
    .await
}

/// Record the operation in a savepoint, so a lost race leaves the outer transaction usable on
/// PostgreSQL too; `false` on that lost race.
async fn record_once(
    operation: &RegisteredOperation,
    log: &OperationLog,
    target: &Target,
    rerun: bool,
    run_id: Option<&str>,
) -> laravel::Result<bool> {
    let recorded = db::transaction(async |_| {
        log.record(target, operation.name(), operation.mode(), rerun, run_id)
            .await
    })
    .await;
    match recorded {
        Ok(()) => Ok(true),
        Err(error) if db::is_unique_violation(&error) => Ok(false),
        Err(error) => Err(error),
    }
}

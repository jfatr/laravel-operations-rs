//! Which operations apply where, and running one of them.

use crate::{Mode, OperationLog, Operations, ProcessOperationJob, RegisteredOperation, Target};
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

/// How a run hands the operation its work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dispatch {
    /// Run it here, in the transaction that records it.
    Sync,
    /// Push a [`ProcessOperationJob`] to this queue (`None`: the connection's choice). The job is
    /// held until the record commits.
    Async(Option<String>),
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
    process(operation, log, target, rerun, &Dispatch::Sync, true).await
}

/// Like [`run`], but `dispatch` says whether the work runs here or on the queue, and with
/// `record` false nothing is recorded (PHP's `--test`), so the operation stays pending.
///
/// # Errors
///
/// Returns the operation's or the dispatch's error, after rolling back the record.
pub async fn process(
    operation: &RegisteredOperation,
    log: &OperationLog,
    target: &Target,
    rerun: bool,
    dispatch: &Dispatch,
    record: bool,
) -> laravel::Result<bool> {
    db::transaction(async |_| {
        if record {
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
        }
        match dispatch {
            Dispatch::Sync => operation.process(target).await?,
            Dispatch::Async(queue) => {
                let job = ProcessOperationJob {
                    operation: operation.name().to_owned(),
                    target: target.key().to_owned(),
                };
                let pending = laravel::queue::dispatch(job);
                match queue {
                    Some(queue) => pending.on_queue(queue.clone()).await?,
                    None => pending.await?,
                };
            }
        }
        Ok(true)
    })
    .await
}

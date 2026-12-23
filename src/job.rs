//! The queued job of an asynchronous operation, the equivalent of PHP's `OneTimeOperationProcessJob`.

use crate::{Error, OperationLog, Operations, OperationsConfig, runner};
use laravel::db;

/// Runs one operation on one target from a queue worker.
///
/// `operations:process` records an [asynchronous](crate::Operation::is_async) operation's run as
/// queued, with a fresh `run_id`, then pushes this job from its own context, outside any target's
/// context and transaction, so the job carries no tenant's context values. The worker finds the
/// operation by name in the registered [`Operations`], enters the target's context and, in one
/// database transaction, claims the run in the target's tracking table and does the operation's
/// work. The claim and the work commit together, so the run happens once: a second delivery of
/// the job, or the job of a run a later run superseded, finds nothing to claim and does nothing,
/// and a failed attempt leaves neither changes nor a claim, so a retry runs it again.
///
/// The job is deliberately not a unique job: the claim already makes a second one harmless, while
/// the lock of a job the queue lost would skip every later push of a run that is still due.
#[derive(Debug, Clone, laravel::queue::Queueable)]
pub struct ProcessOperationJob {
    /// The operation's name, as recorded in the tracking table.
    pub operation: String,
    /// The key of the target it runs on.
    pub target: String,
    /// Whether the target is the central one; otherwise `target` is a tenant's key, even when that
    /// key is [`Target::CENTRAL_KEY`](crate::Target::CENTRAL_KEY).
    pub central: bool,
    /// The queued run the job claims. `None` under `operations:process --test`, which records
    /// nothing: the work then runs unclaimed. A job pushed by 0.2 carries none either.
    pub run_id: Option<String>,
}

#[laravel::queue::job]
impl ProcessOperationJob {
    async fn handle(self) -> laravel::Result<()> {
        let operations = laravel::resolve::<Operations>().await?;
        let operation = operations
            .find(&self.operation)
            .ok_or_else(|| Error::UnknownOperation(self.operation.clone()))?;
        let targets = operations.target_resolver();
        let target = if self.central {
            targets.central()
        } else {
            targets
                .tenants(std::slice::from_ref(&self.target))
                .await?
                .into_iter()
                .next()
                .ok_or_else(|| Error::UnknownTenants(vec![self.target.clone()]))?
        };
        let table = OperationsConfig::current().table;
        targets
            .run(
                &target,
                Box::pin(async {
                    match &self.run_id {
                        Some(run_id) => {
                            let log = OperationLog::new(targets, &target, &table);
                            runner::run_claimed(operation, &log, &target, run_id, false)
                                .await
                                .map(|_| ())
                        }
                        None => db::transaction(async |_| operation.process(&target).await).await,
                    }
                }),
            )
            .await
    }
}

//! The queued job of an asynchronous operation, the equivalent of PHP's `OneTimeOperationProcessJob`.

use crate::{Error, Operations, Target};
use laravel::db;

/// Runs one operation on one target from a queue worker.
///
/// `operations:process` dispatches it for an [asynchronous](crate::Operation::is_async) operation,
/// after recording the operation, so the worker doesn't record it again. The worker finds the
/// operation by name in the registered [`Operations`], enters the target's context and runs the
/// operation's work in a database transaction, so a failed attempt leaves no partial changes.
#[derive(Debug, Clone, laravel::queue::Queueable)]
pub struct ProcessOperationJob {
    /// The operation's name, as recorded in the tracking table.
    pub operation: String,
    /// The key of the target it runs on: [`Target::CENTRAL_KEY`] or a tenant's.
    pub target: String,
}

#[laravel::queue::job]
impl ProcessOperationJob {
    async fn handle(self) -> laravel::Result<()> {
        let operations = laravel::resolve::<Operations>().await?;
        let operation = operations
            .find(&self.operation)
            .ok_or_else(|| Error::UnknownOperation(self.operation.clone()))?;
        let targets = operations.target_resolver();
        let target = if self.target == Target::CENTRAL_KEY {
            targets.central()
        } else {
            targets
                .tenants(std::slice::from_ref(&self.target))
                .await?
                .into_iter()
                .next()
                .ok_or_else(|| Error::UnknownTenants(vec![self.target.clone()]))?
        };
        targets
            .run(
                &target,
                Box::pin(async {
                    db::transaction(async |_| operation.process(&target).await).await
                }),
            )
            .await
    }
}

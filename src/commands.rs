//! The `operations:process`, `operations:status` and `operations:make` console commands.

use crate::registry_source::{RegistryTarget, add_entry, registry_target};
use crate::{
    Due, Error, Mode, OperationLog, Operations, OperationsConfig, ProcessOperationJob, Record,
    RegisteredOperation, Target, applies_to, due, runner,
};
use laravel::config::cache::StoreConfig;
use laravel::console::{Command, Commands, Console, clap};
use laravel::time::ToSpan;
use std::path::{Path, PathBuf};

/// Name of the cache lock `operations:process --isolated` takes.
pub const ISOLATION_LOCK: &str = "operations:process";

/// Register the four commands. [`service_provider`](crate::service_provider) calls it; call it
/// yourself only when registering the [`Operations`] service by hand.
pub fn register_commands(commands: &mut Commands) {
    commands
        .add::<ProcessOperations>()
        .add::<OperationsStatus>()
        .add::<ShowOperations>()
        .add::<MakeOperation>();
}

/// Print a package error and fail with status 1; let any other error fail the command.
fn refuse(console: &mut Console, error: laravel::Error) -> laravel::Result<u8> {
    if let Some(error) = error.downcast_ref::<Error>() {
        console.error(error.to_string());
        return Ok(1);
    }
    Err(error)
}

/// `--tenants` values, refusing an empty one rather than reading it as every tenant.
fn tenant_keys(values: &[String]) -> Result<Vec<String>, Error> {
    if values.iter().any(|key| key.trim().is_empty()) {
        return Err(Error::EmptyTenantKey);
    }
    Ok(values.to_vec())
}

fn label(operation: &RegisteredOperation, target: &Target) -> String {
    format!("{} [{}]", operation.name(), target.key())
}

/// Run the pending automatic one-time operations, or a single operation by name.
#[derive(Debug, clap::Parser)]
#[command(name = "operations:process")]
#[allow(clippy::struct_excessive_bools)] // One per command-line flag.
pub struct ProcessOperations {
    /// Run only this operation, the only way to run a manual one.
    operation: Option<String>,
    /// Restrict the run to these tenants (repeat it, or separate keys with commas).
    #[arg(long, value_delimiter = ',')]
    tenants: Vec<String>,
    /// List what would run without running it.
    #[arg(long)]
    pretend: bool,
    /// Run the named operation again where it was already processed.
    #[arg(long)]
    rerun: bool,
    /// Run a manual operation without asking for confirmation.
    #[arg(long)]
    force: bool,
    /// Fail when another run holds the lock, which expires after `isolation_lock_minutes`.
    #[arg(long)]
    isolated: bool,
    /// Process without recording the operations as processed, so they can run again.
    #[arg(long)]
    test: bool,
    /// Push every operation to the queue, whatever the operation says.
    #[arg(long = "async")]
    force_async: bool,
    /// Run every operation here, whatever the operation says.
    #[arg(long = "sync")]
    force_sync: bool,
    /// The queue asynchronous operations are pushed to.
    #[arg(long)]
    queue: Option<String>,
    /// Process only the pending operations with one of these tags (repeat it).
    #[arg(long = "tag")]
    tags: Vec<String>,
}

impl Command for ProcessOperations {
    async fn handle(self, console: &mut Console) -> laravel::Result<u8> {
        let operations = laravel::resolve::<Operations>().await?;
        let config = OperationsConfig::current();
        if !self.isolated {
            return self.process(console, &operations, &config).await;
        }
        let lock = match isolation_store(&config) {
            Ok(store) => laravel::cache::store(&store)?.lock(
                ISOLATION_LOCK,
                i64::from(config.isolation_lock_minutes).minutes(),
            ),
            Err(error) => return refuse(console, error.into()),
        };
        let status = lock
            .get(|| self.process(console, &operations, &config))
            .await?;
        if let Some(status) = status {
            Ok(status)
        } else {
            console.error(Error::Locked.to_string());
            Ok(1)
        }
    }
}

/// The store `--isolated` locks in, refusing one whose lock isn't shared between processes: each
/// process has its own `memory` store, so its lock would isolate nothing. A failover store takes
/// every lock in its first store, so that is the store judged.
fn isolation_store(config: &OperationsConfig) -> Result<String, Error> {
    let cache = &laravel::config().cache;
    let name = config
        .isolation_store
        .clone()
        .unwrap_or_else(|| cache.default.clone());
    let mut lock_store = name.clone();
    let mut visited = Vec::new();
    loop {
        if visited.contains(&lock_store) {
            return Err(Error::IsolationNeedsSharedStore(name, lock_store));
        }
        visited.push(lock_store.clone());
        match cache.stores.get(&lock_store) {
            None => return Err(Error::UnknownIsolationStore(lock_store)),
            Some(StoreConfig::Memory | StoreConfig::Discard) => {
                return Err(Error::IsolationNeedsSharedStore(name, lock_store));
            }
            Some(StoreConfig::Failover(failover)) => match failover.stores.first() {
                Some(first) => lock_store.clone_from(first),
                None => return Err(Error::IsolationNeedsSharedStore(name, lock_store)),
            },
            Some(_) => return Ok(name),
        }
    }
}

/// What a run did, for its exit status and its closing message.
#[derive(Default)]
struct Outcome {
    failed: bool,
    manual_pending: usize,
}

impl ProcessOperations {
    async fn process(
        &self,
        console: &mut Console,
        operations: &Operations,
        config: &OperationsConfig,
    ) -> laravel::Result<u8> {
        let result = async {
            if self.tags.iter().any(|tag| tag.trim().is_empty()) {
                return Err(Error::EmptyTag.into());
            }
            if self.force_async && self.force_sync {
                return Err(Error::SyncAndAsync.into());
            }
            if self.test {
                console.warn("Testmode! Operation won't be tagged as `processed`");
            }
            let keys = tenant_keys(&self.tenants)?;
            let tenants = operations.target_resolver().tenants(&keys).await?;
            let mut outcome = Outcome::default();
            match self.operation.as_deref().filter(|name| !name.is_empty()) {
                Some(name) => {
                    let operation = operations.find(name).ok_or_else(|| {
                        Error::UnknownOperation(crate::registry::normalize(name).to_owned())
                    })?;
                    self.process_one(
                        console,
                        operations,
                        config,
                        operation,
                        &tenants,
                        &mut outcome,
                    )
                    .await?;
                }
                None => {
                    self.process_pending(console, operations, config, &tenants, &mut outcome)
                        .await?;
                }
            }
            Ok::<_, laravel::Error>(outcome)
        }
        .await;
        match result {
            Ok(outcome) => Ok(u8::from(outcome.failed)),
            Err(error) => refuse(console, error),
        }
    }

    /// The operations with one of the `--tag` tags, or all of them without `--tag`.
    fn tagged<'a>(&self, operations: Vec<Due<'a>>) -> Vec<Due<'a>> {
        if self.tags.is_empty() {
            return operations;
        }
        operations
            .into_iter()
            .filter(|due| {
                due.operation
                    .tag()
                    .is_some_and(|tag| self.tags.iter().any(|wanted| wanted == tag))
            })
            .collect()
    }

    /// Whether the operation goes to the queue on this run, and to which queue. An empty queue
    /// name is no queue, as PHP's `if ($this->queue)` and `getQueue() ?: null`.
    fn dispatch(&self, operation: &RegisteredOperation) -> Dispatch {
        let asynchronous = if self.force_async {
            true
        } else if self.force_sync {
            false
        } else {
            operation.is_async()
        };
        if asynchronous {
            let named = |queue: &&str| !queue.trim().is_empty();
            Dispatch::Async(
                self.queue
                    .as_deref()
                    .filter(named)
                    .or_else(|| operation.queue().filter(named))
                    .map(ToOwned::to_owned),
            )
        } else {
            Dispatch::Sync
        }
    }

    async fn process_pending(
        &self,
        console: &mut Console,
        operations: &Operations,
        config: &OperationsConfig,
        tenants: &[Target],
        outcome: &mut Outcome,
    ) -> laravel::Result<()> {
        let central = operations.target_resolver().central();
        if !self
            .process_target(
                console,
                operations,
                config,
                &central,
                Selection::Due,
                outcome,
            )
            .await?
        {
            console.error("Central operations failed; tenant operations were not run.");
            return Ok(());
        }

        for tenant in tenants {
            let result = self
                .process_target(console, operations, config, tenant, Selection::Due, outcome)
                .await
                .map(|_| ());
            Self::visit_tenant(console, outcome, tenant, result);
        }

        if outcome.manual_pending > 0 {
            console.info(format!(
                "{} manual operation run(s) pending; see `operations:status` and run them by name.",
                outcome.manual_pending
            ));
        }
        Ok(())
    }

    /// Run or queue the selected operations on the target in name order: the due automatic ones,
    /// or one named operation; `false` when one failed, which stops the operations after it on
    /// that target. Bulk and named runs share this sequence, so each check lives here once.
    ///
    /// The target is entered once per block: run the synchronous operations up to the next
    /// asynchronous one, then record the asynchronous ones that follow as queued runs; leave it
    /// and push their jobs in order from the command's own context, then enter it again for the
    /// next block. A run recorded but not pushed (the process stopped, or its push failed) stays
    /// due, and the next run pushes it again under the same `run_id`, which its job claims once.
    async fn process_target<'a>(
        &self,
        console: &mut Console,
        operations: &'a Operations,
        config: &OperationsConfig,
        target: &Target,
        selection: Selection<'a>,
        outcome: &mut Outcome,
    ) -> laravel::Result<bool> {
        let targets = operations.target_resolver();
        let mut listed: Option<Vec<Planned<'a>>> = None;
        let mut index = 0;
        loop {
            let mut to_push = Vec::new();
            let mut failure = None;
            targets
                .run(
                    target,
                    Box::pin(async {
                        let log = OperationLog::new(targets, target, &config.table);
                        if listed.is_none() {
                            if !log.is_tracked().await? {
                                if let Selection::Named(_) = selection {
                                    console.error(untracked(target));
                                    outcome.failed = true;
                                } else {
                                    console.warn(untracked(target));
                                }
                                listed = Some(Vec::new());
                                return Ok(());
                            }
                            let due = match selection {
                                Selection::Due => {
                                    outcome.manual_pending +=
                                        due(operations, &log, target, Mode::Manual).await?.len();
                                    self.tagged(
                                        due(operations, &log, target, Mode::Automatic).await?,
                                    )
                                    .into_iter()
                                    .map(|due| (due, false))
                                    .collect()
                                }
                                Selection::Named(operation) => self
                                    .named_due(console, operation, &log, target)
                                    .await?
                                    .into_iter()
                                    .collect(),
                            };
                            listed = Some(self.plan_all(console, target, due));
                            if self.pretend {
                                return Ok(());
                            }
                        }
                        let listed = listed.as_deref().unwrap_or_default();
                        failure = self
                            .run_sync_block(console, listed, &mut index, &log, target)
                            .await;
                        if failure.is_none() {
                            failure = self
                                .record_async_block(
                                    console,
                                    listed,
                                    &mut index,
                                    &log,
                                    target,
                                    &mut to_push,
                                )
                                .await;
                        }
                        Ok(())
                    }),
                )
                .await?;
            let listed = listed.as_deref().unwrap_or_default();
            if self.pretend {
                for planned in listed {
                    console.line(format!("{} WOULD RUN", label(planned.operation, target)));
                }
                return Ok(true);
            }
            for push in to_push {
                if !self.push_and_report(console, outcome, target, push).await {
                    return Ok(false);
                }
            }
            if let Some((operation, error)) = failure {
                Self::fail(console, outcome, operation, target, error);
                return Ok(false);
            }
            if index >= listed.len() {
                return Ok(true);
            }
        }
    }

    async fn process_one(
        &self,
        console: &mut Console,
        operations: &Operations,
        config: &OperationsConfig,
        operation: &RegisteredOperation,
        tenants: &[Target],
        outcome: &mut Outcome,
    ) -> laravel::Result<()> {
        let targets = operations.target_resolver();
        let tenants_given = !self.tenants.is_empty();
        let central = targets.central();
        let runs_centrally = operation.targets(&central);

        if runs_centrally && tenants_given {
            return Err(Error::CentralWithTenants(operation.name().to_owned()).into());
        }
        if !runs_centrally && operation.is_manual() && !tenants_given {
            return Err(Error::ManualWithoutTenants(operation.name().to_owned()).into());
        }

        let selected = if runs_centrally {
            vec![central]
        } else {
            let (applicable, foreign): (Vec<&Target>, Vec<&Target>) = tenants
                .iter()
                .partition(|tenant| applies_to(operation, tenant, tenants_given));
            if tenants_given && !foreign.is_empty() {
                return Err(Error::NotApplicable(
                    operation.name().to_owned(),
                    foreign
                        .iter()
                        .map(|tenant| tenant.key().to_owned())
                        .collect(),
                )
                .into());
            }
            applicable.into_iter().cloned().collect()
        };

        let keys = selected
            .iter()
            .map(Target::key)
            .collect::<Vec<_>>()
            .join(", ");
        if operation.is_manual() && !self.pretend && !self.force {
            let question = format!("Run manual operation {} on: {keys}?", operation.name());
            if !console.confirm(question).default(false).await? {
                console.info("Operation not run.");
                return Ok(());
            }
        }

        for target in &selected {
            let result = self
                .process_target(
                    console,
                    operations,
                    config,
                    target,
                    Selection::Named(operation),
                    outcome,
                )
                .await
                .map(|_| ());
            if target.is_central() {
                result?;
            } else {
                Self::visit_tenant(console, outcome, target, result);
            }
        }
        Ok(())
    }

    /// Decide, in the target's context, what to do with each due operation (`true`: run it again),
    /// printing and dropping the ones to skip. This is the one place a run's flags meet an
    /// operation's state.
    fn plan_all<'a>(
        &self,
        console: &mut Console,
        target: &Target,
        due: Vec<(Due<'a>, bool)>,
    ) -> Vec<Planned<'a>> {
        due.into_iter()
            .filter_map(|(due, rerun)| match self.plan(&due, rerun) {
                Action::Skip(reason) => {
                    console.line(format!("{} {reason}", label(due.operation, target)));
                    None
                }
                action => Some(Planned {
                    operation: due.operation,
                    action,
                }),
            })
            .collect()
    }

    /// What to do with one due operation: whether it runs here or on the queue (and which queue),
    /// whether it is recorded, and whether a run already waiting for its job is taken over or
    /// pushed again.
    fn plan(&self, due: &Due<'_>, rerun: bool) -> Action {
        // An explicit rerun starts a new run, which supersedes one still waiting.
        let waiting = due.queued_run.clone().filter(|_| !rerun);
        match (self.dispatch(due.operation), self.test, waiting) {
            // As PHP's test mode, `--test` handles only operations never recorded: a queued run is
            // its job's to do.
            (_, true, Some(_)) => Action::Skip("QUEUED, its job will run it"),
            (Dispatch::Sync, true, None) => Action::RunUnrecorded,
            (Dispatch::Async(queue), true, None) => Action::QueueUnrecorded(queue),
            (Dispatch::Sync, false, Some(run_id)) => Action::TakeOver(run_id),
            (Dispatch::Async(queue), false, Some(run_id)) => Action::QueueAgain(run_id, queue),
            (Dispatch::Sync, false, None) => Action::Run { rerun },
            (Dispatch::Async(queue), false, None) => Action::Queue { rerun, queue },
        }
    }

    /// The named operation as due on a target, checked in the target's context, and whether it
    /// runs again; `None` to skip it: it was processed there and reprocessing it wasn't asked for
    /// or confirmed. A queued run still waiting for its job is pushed again without asking.
    async fn named_due<'a>(
        &self,
        console: &mut Console,
        operation: &'a RegisteredOperation,
        log: &OperationLog,
        target: &Target,
    ) -> laravel::Result<Option<(Due<'a>, bool)>> {
        let fresh = Due {
            operation,
            queued_run: None,
        };
        if self.rerun {
            return Ok(Some((fresh, true)));
        }
        let Some(record) = log.find(target, operation.name()).await? else {
            return Ok(Some((fresh, false)));
        };
        if let Some(run_id) = record.queued_run() {
            let queued = Due {
                operation,
                queued_run: Some(run_id.to_owned()),
            };
            return Ok(Some((queued, false)));
        }
        let label = label(operation, target);
        let question = format!("{label} was processed before. Process it again?");
        if self.pretend || !console.confirm(question).default(false).await? {
            console.line(format!("{label} ALREADY PROCESSED, use --rerun"));
            return Ok(None);
        }
        Ok(Some((fresh, true)))
    }

    /// Settle one tenant's visit: an error there (entering its context, reading its tracking
    /// table) fails the run and is reported, but the other tenants are still visited.
    fn visit_tenant(
        console: &mut Console,
        outcome: &mut Outcome,
        tenant: &Target,
        result: laravel::Result<()>,
    ) {
        if let Err(error) = result {
            outcome.failed = true;
            console.error(format!("Tenant {} failed: {error}", tenant.key()));
            laravel::report(error);
        }
    }

    /// Push a job from the command's own context, outside any target's context and transaction,
    /// to the queue decided in the target's context; `push` never decides it again.
    async fn push(target: &Target, push: &Push<'_>) -> laravel::Result<()> {
        let job = ProcessOperationJob {
            operation: push.operation.name().to_owned(),
            target: target.key().to_owned(),
            central: target.is_central(),
            run_id: push.run_id.clone(),
        };
        // The job isn't unique, so its push is never skipped and there is no `None` to handle.
        let pending = laravel::queue::dispatch(job);
        match &push.queue {
            Some(queue) => pending.on_queue(queue.clone()).await?,
            None => pending.await?,
        };
        Ok(())
    }

    /// Push the job of a recorded run (`run_id`, or none under `--test`) and print it; `false`
    /// when the push failed, which fails the run. A recorded run whose push failed stays due.
    async fn push_and_report(
        &self,
        console: &mut Console,
        outcome: &mut Outcome,
        target: &Target,
        push: Push<'_>,
    ) -> bool {
        let operation = push.operation;
        let recorded = push.run_id.is_some();
        let again = push.again;
        let label = label(operation, target);
        match Self::push(target, &push).await {
            Ok(()) if again => {
                console.line(format!("{label} DISPATCHED again"));
                true
            }
            Ok(()) => {
                console.line(format!("{label} DISPATCHED"));
                true
            }
            Err(error) if recorded => {
                outcome.failed = true;
                let next = if operation.is_manual() {
                    "run it again by name"
                } else {
                    "the next operations:process queues it again"
                };
                console.error(format!(
                    "{label}: recorded, but its job could not be queued, so it stays due \
                     ({next}): {error}"
                ));
                laravel::report(error);
                false
            }
            Err(error) => {
                Self::fail(console, outcome, operation, target, error);
                false
            }
        }
    }

    /// Record, in the target's context, the queued runs from `index` up to the next action that
    /// runs here, and add each job to `to_push` as planned. Stops at the first failure, which it
    /// returns.
    async fn record_async_block<'a>(
        &self,
        console: &mut Console,
        listed: &[Planned<'a>],
        index: &mut usize,
        log: &OperationLog,
        target: &Target,
        to_push: &mut Vec<Push<'a>>,
    ) -> Option<(&'a RegisteredOperation, laravel::Error)> {
        while let Some(planned) = listed.get(*index) {
            let operation = planned.operation;
            let push = |run_id, again, queue: &Option<String>| Push {
                operation,
                run_id,
                again,
                queue: queue.clone(),
            };
            match &planned.action {
                Action::Queue { rerun, queue } => {
                    match runner::record(operation, log, target, *rerun).await {
                        Ok(Some(run_id)) => to_push.push(push(Some(run_id), false, queue)),
                        Ok(None) => console.line(format!(
                            "{} ALREADY PROCESSED by another run",
                            label(operation, target)
                        )),
                        Err(error) => {
                            *index += 1;
                            return Some((operation, error));
                        }
                    }
                }
                Action::QueueAgain(run_id, queue) => {
                    to_push.push(push(Some(run_id.clone()), true, queue));
                }
                Action::QueueUnrecorded(queue) => to_push.push(push(None, false, queue)),
                _ => break,
            }
            *index += 1;
        }
        None
    }

    /// Run the actions from `index` up to the next queued one in the current context, stopping at
    /// the first failure, which it returns.
    async fn run_sync_block<'a>(
        &self,
        console: &mut Console,
        listed: &[Planned<'a>],
        index: &mut usize,
        log: &OperationLog,
        target: &Target,
    ) -> Option<(&'a RegisteredOperation, laravel::Error)> {
        while let Some(planned) = listed.get(*index) {
            if planned.action.is_queued() {
                break;
            }
            *index += 1;
            if let Err(error) = Self::run_here(console, planned, log, target).await {
                return Some((planned.operation, error));
            }
        }
        None
    }

    /// Run a synchronous operation as planned, inside the target's context, and print it: in the
    /// transaction that records it, unrecorded (`--test`), or taking over a run still waiting for
    /// its job, claimed like its job would, so the two never both run it.
    async fn run_here(
        console: &mut Console,
        planned: &Planned<'_>,
        log: &OperationLog,
        target: &Target,
    ) -> laravel::Result<()> {
        let operation = planned.operation;
        let label = label(operation, target);
        let ran = match &planned.action {
            Action::Run { rerun } => runner::run(operation, log, target, *rerun).await?,
            Action::RunUnrecorded => {
                runner::run_unrecorded(operation, target).await?;
                true
            }
            Action::TakeOver(run_id) => {
                runner::run_claimed(operation, log, target, run_id, true).await?
            }
            _ => unreachable!("queued actions are pushed, not run here"),
        };
        if ran {
            console.line(format!("{label} DONE"));
        } else {
            console.line(format!("{label} ALREADY PROCESSED by another run"));
        }
        Ok(())
    }

    /// Report a failed operation, its push or its record, and fail the run.
    fn fail(
        console: &mut Console,
        outcome: &mut Outcome,
        operation: &RegisteredOperation,
        target: &Target,
        error: laravel::Error,
    ) {
        outcome.failed = true;
        console.error(format!("{}: {error}", label(operation, target)));
        laravel::report(error);
    }
}

/// What `operations:process` does with one due operation, decided once by
/// [`ProcessOperations::plan`] in the target's context.
enum Action {
    /// Run it here, in the transaction that records it (again, when `rerun`).
    Run { rerun: bool },
    /// Run it here without recording it (`--test`).
    RunUnrecorded,
    /// Run here the queued run with this `run_id`, claiming it so its job does nothing.
    TakeOver(String),
    /// Record a queued run (again, when `rerun`), then push its job to `queue`.
    Queue { rerun: bool, queue: Option<String> },
    /// Push again the job of the queued run with this `run_id`, to this queue.
    QueueAgain(String, Option<String>),
    /// Push a job without recording anything (`--test`), to this queue.
    QueueUnrecorded(Option<String>),
    /// Leave it, printing why.
    Skip(&'static str),
}

impl Action {
    /// Whether its job goes to the queue rather than running here.
    const fn is_queued(&self) -> bool {
        matches!(
            self,
            Self::Queue { .. } | Self::QueueAgain(..) | Self::QueueUnrecorded(_)
        )
    }
}

/// A due operation with its planned action.
struct Planned<'a> {
    operation: &'a RegisteredOperation,
    action: Action,
}

/// A job to push once the target's context is left, as decided inside it.
struct Push<'a> {
    operation: &'a RegisteredOperation,
    /// The queued run the job claims; `None` under `--test`.
    run_id: Option<String>,
    /// Whether the run was queued before and is pushed again.
    again: bool,
    /// The queue, as decided in the target's context (`None`: the connection's choice).
    queue: Option<String>,
}

/// Which operations [`ProcessOperations::process_target`] runs on a target.
#[derive(Clone, Copy)]
enum Selection<'a> {
    /// The due automatic operations, filtered by `--tag`.
    Due,
    /// One operation, by name.
    Named(&'a RegisteredOperation),
}

/// The warning for a target without its tracking table.
fn untracked(target: &Target) -> String {
    if target.is_central() {
        "Central tracking table is missing, run the migrations; central operations skipped."
            .to_owned()
    } else {
        format!(
            "Tenant {} has no tracking table, run its migrations; skipped.",
            target.key()
        )
    }
}

/// Whether `operations:process` runs an operation here or pushes it to a queue.
enum Dispatch {
    /// Run it here, in the transaction that records it.
    Sync,
    /// Push a [`ProcessOperationJob`] to this queue (`None`: the connection's choice).
    Async(Option<String>),
}

/// Show which one-time operations ran, or are pending, centrally and in each tenant.
#[derive(Debug, clap::Parser)]
#[command(name = "operations:status")]
pub struct OperationsStatus {
    /// Restrict the report to these tenants (repeat it, or separate keys with commas).
    #[arg(long, value_delimiter = ',')]
    tenants: Vec<String>,
    /// Only list what has not run yet.
    #[arg(long)]
    pending: bool,
}

impl Command for OperationsStatus {
    async fn handle(self, console: &mut Console) -> laravel::Result<u8> {
        let operations = laravel::resolve::<Operations>().await?;
        let config = OperationsConfig::current();
        let result = async {
            let keys = tenant_keys(&self.tenants)?;
            let targets = operations.target_resolver();
            let tenants = targets.tenants(&keys).await?;
            let mut rows = Vec::new();
            for target in std::iter::once(targets.central()).chain(tenants) {
                targets
                    .run(
                        &target,
                        Box::pin(self.rows(&operations, &config, &target, &mut rows)),
                    )
                    .await?;
            }
            Ok::<_, laravel::Error>(rows)
        }
        .await;
        let rows = match result {
            Ok(rows) => rows,
            Err(error) => return refuse(console, error),
        };
        if rows.is_empty() {
            console.info(if self.pending {
                "No pending operations."
            } else {
                "No operations."
            });
        } else {
            console.table(["Operation", "Mode", "Target", "Status"], rows);
        }
        Ok(0)
    }
}

impl OperationsStatus {
    async fn rows(
        &self,
        operations: &Operations,
        config: &OperationsConfig,
        target: &Target,
        rows: &mut Vec<[String; 4]>,
    ) -> laravel::Result<()> {
        let log = OperationLog::new(operations.target_resolver(), target, &config.table);
        if !log.is_tracked().await? {
            return Ok(());
        }
        let processed = log.processed(target).await?;
        for operation in operations.all() {
            if !applies_to(operation, target, false) {
                continue;
            }
            let record = processed.get(operation.name());
            if record.is_some_and(|record| record.queued_run().is_none()) && self.pending {
                continue;
            }
            let at = |record: &Record| record.processed_at.strftime("%Y-%m-%d %H:%M:%S");
            rows.push([
                operation.name().to_owned(),
                operation.mode().to_string(),
                target.key().to_owned(),
                match record {
                    None => "pending".to_owned(),
                    Some(record) if record.queued_run().is_some() => {
                        format!("queued {}", at(record))
                    }
                    Some(record) => format!("processed {}", at(record)),
                },
            ]);
        }
        Ok(())
    }
}

/// List every one-time operation per target, PHP's `operations:show`: pending, processed, and
/// disposed (recorded, but no longer registered).
#[derive(Debug, clap::Parser)]
#[command(name = "operations:show")]
pub struct ShowOperations {
    /// Only these statuses: pending, queued, processed, disposed.
    filter: Vec<String>,
    /// Restrict the list to these tenants (repeat it, or separate keys with commas).
    #[arg(long, value_delimiter = ',')]
    tenants: Vec<String>,
}

const PENDING: &str = "pending";
const QUEUED: &str = "queued";
const PROCESSED: &str = "processed";
const DISPOSED: &str = "disposed";

impl Command for ShowOperations {
    async fn handle(self, console: &mut Console) -> laravel::Result<u8> {
        let operations = laravel::resolve::<Operations>().await?;
        let config = OperationsConfig::current();
        let result = async {
            let filters: Vec<String> = self
                .filter
                .iter()
                .map(|filter| filter.to_lowercase())
                .collect();
            if filters
                .iter()
                .any(|filter| ![PENDING, QUEUED, PROCESSED, DISPOSED].contains(&filter.as_str()))
            {
                return Err(Error::InvalidFilter.into());
            }
            let keys = tenant_keys(&self.tenants)?;
            let targets = operations.target_resolver();
            let tenants = targets.tenants(&keys).await?;
            let mut rows = Vec::new();
            for target in std::iter::once(targets.central()).chain(tenants) {
                targets
                    .run(
                        &target,
                        Box::pin(show_rows(
                            &operations,
                            &config,
                            &target,
                            &filters,
                            &mut rows,
                        )),
                    )
                    .await?;
            }
            Ok::<_, laravel::Error>(rows)
        }
        .await;
        let rows = match result {
            Ok(rows) => rows,
            Err(error) => return refuse(console, error),
        };
        if rows.is_empty() {
            console.info("No operations found.");
        } else {
            console.table(
                ["Operation", "Target", "Status", "Processed at", "Tag"],
                rows,
            );
        }
        Ok(0)
    }
}

async fn show_rows(
    operations: &Operations,
    config: &OperationsConfig,
    target: &Target,
    filters: &[String],
    rows: &mut Vec<[String; 5]>,
) -> laravel::Result<()> {
    let log = OperationLog::new(operations.target_resolver(), target, &config.table);
    if !log.is_tracked().await? {
        return Ok(());
    }
    let wanted = |status: &str| filters.is_empty() || filters.iter().any(|filter| filter == status);
    let processed = log.processed(target).await?;
    let at = |record: &Record| {
        record
            .processed_at
            .strftime("%Y-%m-%d %H:%M:%S")
            .to_string()
    };
    let mut disposed: Vec<_> = processed
        .iter()
        .filter(|(name, _)| operations.find(name).is_none())
        .collect();
    disposed.sort_by(|left, right| left.0.cmp(right.0));
    if wanted(DISPOSED) {
        for (name, time) in disposed {
            rows.push([
                name.clone(),
                target.key().to_owned(),
                DISPOSED.to_owned(),
                at(time),
                String::new(),
            ]);
        }
    }
    for operation in operations.all() {
        let processed_at = processed.get(operation.name());
        if processed_at.is_none() && !applies_to(operation, target, false) {
            continue;
        }
        let status = match processed_at {
            None => PENDING,
            Some(record) if record.queued_run().is_some() => QUEUED,
            Some(_) => PROCESSED,
        };
        if !wanted(status) {
            continue;
        }
        rows.push([
            operation.name().to_owned(),
            target.key().to_owned(),
            status.to_owned(),
            processed_at.map_or_else(String::new, at),
            operation.tag().unwrap_or_default().to_owned(),
        ]);
    }
    Ok(())
}

/// Create a timestamped one-time operation file.
#[derive(Debug, clap::Parser)]
#[command(name = "operations:make", visible_alias = "make:operation")]
pub struct MakeOperation {
    /// Snake or camel case name of the operation.
    name: String,
    /// Write only `process`, leaving every setting at its default.
    #[arg(short, long)]
    essential: bool,
}

/// The line `operations:make` inserts new operations before, in the registry file.
pub const REGISTRY_MARKER: &str = "// operations:make";

/// The stub `operations:make` writes; `{{ struct }}` becomes the operation's type name. Publish a
/// copy at `stubs/operation.stub` in the application to customise it.
pub const STUB: &str = include_str!("../stubs/operation.stub");

/// The stub `operations:make --essential` writes: only `process`. Publish a copy at
/// `stubs/operation-essential.stub` in the application to customise it.
pub const ESSENTIAL_STUB: &str = include_str!("../stubs/operation-essential.stub");

impl Command for MakeOperation {
    fn handle(self, console: &mut Console) -> impl Future<Output = laravel::Result<u8>> + Send {
        std::future::ready(self.make(console))
    }
}

impl MakeOperation {
    fn make(&self, console: &mut Console) -> laravel::Result<u8> {
        let config = OperationsConfig::current();
        let base_path = laravel::config().app.base_path.clone();
        match make(
            &base_path,
            &config,
            &self.name,
            self.essential,
            laravel::now().timestamp(),
        ) {
            Ok(made) => {
                console.info(format!(
                    "Operation [{}] created at {}.",
                    made.name,
                    made.path.display()
                ));
                match &made.unregistered {
                    None => console.info(format!("Registered in {}.", made.registry.display())),
                    Some(reason) => console.warn(format!(
                        "Add \"{}\" to the operations! list by hand: {reason} in {}.",
                        made.name,
                        made.registry.display()
                    )),
                }
                Ok(0)
            }
            Err(error) => refuse(console, error),
        }
    }
}

/// What `operations:make` wrote.
#[derive(Debug)]
struct Made {
    name: String,
    path: PathBuf,
    registry: PathBuf,
    /// Why the operation wasn't added to the registry, when it wasn't.
    unregistered: Option<String>,
}

fn resolve(base_path: &Path, path: &str) -> PathBuf {
    let path = Path::new(path);
    if path.is_absolute() {
        path.to_owned()
    } else {
        base_path.join(path)
    }
}

/// `GrantExport` or `grant-export` to `grant_export`.
fn snake(name: &str) -> String {
    let mut snake = String::new();
    let mut previous_lower = false;
    for character in name.chars() {
        if character.is_ascii_alphanumeric() {
            if character.is_ascii_uppercase() && previous_lower && !snake.ends_with('_') {
                snake.push('_');
            }
            previous_lower = character.is_ascii_lowercase() || character.is_ascii_digit();
            snake.push(character.to_ascii_lowercase());
        } else {
            if !snake.is_empty() && !snake.ends_with('_') {
                snake.push('_');
            }
            previous_lower = false;
        }
    }
    snake.trim_end_matches('_').to_owned()
}

fn studly(snake: &str) -> String {
    let studly: String = snake
        .split('_')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut characters = part.chars();
            characters.next().map_or_else(String::new, |first| {
                first.to_ascii_uppercase().to_string() + characters.as_str()
            })
        })
        .collect();
    // A leading digit isn't an identifier, and `Self` is the one capitalised keyword.
    if studly.starts_with(|character: char| character.is_ascii_digit()) || studly == "Self" {
        format!("Operation{studly}")
    } else {
        studly
    }
}

fn make(
    base_path: &Path,
    config: &OperationsConfig,
    name: &str,
    essential: bool,
    now: laravel::time::Timestamp,
) -> laravel::Result<Made> {
    let snake = snake(name);
    if snake.is_empty() {
        return Err(Error::InvalidName(name.to_owned()).into());
    }
    let name = format!("{}_{snake}", now.strftime("%Y_%m_%d_%H%M%S"));

    // The registry's `operations!` literal is what the compiler includes, so it wins over the
    // configured directory, which only applies when no list's directory can be read. A new
    // operation is only registered in the list whose directory it was written to.
    let registry = resolve(base_path, &config.registry);
    let contents = std::fs::read_to_string(&registry).ok();
    let target = contents.as_deref().map_or(
        RegistryTarget::Unlisted { directory: None },
        registry_target,
    );
    let (directory, insertion, unregistered) = match target {
        RegistryTarget::Listed {
            directory,
            insertion,
            ..
        } => (Some(directory), Some(insertion), None),
        RegistryTarget::Unreadable(reason) => (
            None,
            None,
            Some(format!("`{REGISTRY_MARKER}` was found but {reason}")),
        ),
        RegistryTarget::Escaped(directory) => {
            return Err(Error::EscapedRegistryDirectory(directory.to_owned()).into());
        }
        RegistryTarget::Unlisted { directory } => (
            directory,
            None,
            Some(if contents.is_some() {
                format!("no `{REGISTRY_MARKER}` line found")
            } else {
                "the registry file doesn't exist".to_owned()
            }),
        ),
    };
    let directory = match directory {
        Some(directory) if Path::new(directory).is_absolute() => {
            return Err(Error::AbsoluteRegistryDirectory(directory.to_owned()).into());
        }
        Some(directory) => base_path.join(directory),
        None => resolve(base_path, &config.directory),
    };

    let path = directory.join(format!("{name}.rs"));
    if path.exists() {
        return Err(Error::AlreadyExists(name).into());
    }
    let (published, bundled) = if essential {
        ("stubs/operation-essential.stub", ESSENTIAL_STUB)
    } else {
        ("stubs/operation.stub", STUB)
    };
    let published = base_path.join(published);
    let stub = if published.exists() {
        std::fs::read_to_string(&published)?
    } else {
        bundled.to_owned()
    };
    std::fs::create_dir_all(&directory)?;
    std::fs::write(&path, stub.replace("{{ struct }}", &studly(&snake)))?;

    let mut unregistered = unregistered;
    if let (Some(contents), Some(insertion)) = (&contents, insertion) {
        match add_entry(contents, &insertion, &name) {
            Some(updated) => std::fs::write(&registry, updated)?,
            None => {
                unregistered = Some(format!(
                    "the list's layout around `{REGISTRY_MARKER}` can't be extended safely"
                ));
            }
        }
    }
    Ok(Made {
        name,
        path,
        registry,
        unregistered,
    })
}

#[cfg(test)]
mod tests {
    use super::{snake, studly};

    #[test]
    fn names_are_snake_cased_and_types_studly_cased() {
        assert_eq!(snake("GrantExportPermission"), "grant_export_permission");
        assert_eq!(snake("grant export-permission"), "grant_export_permission");
        assert_eq!(snake("seedV2Data"), "seed_v2_data");
        assert_eq!(studly("grant_export_permission"), "GrantExportPermission");
        assert_eq!(studly("2fa_backfill"), "Operation2faBackfill");
        assert_eq!(studly("self"), "OperationSelf");
        assert_eq!(studly("target"), "Target");
    }
}

//! The `operations:process`, `operations:status` and `operations:make` console commands.

use crate::registry_source::{RegistryTarget, add_entry, registry_target};
use crate::{
    Error, Mode, OperationLog, Operations, OperationsConfig, RegisteredOperation, Target,
    applies_to, pending, runner,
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
    fn tagged<'a>(&self, operations: Vec<&'a RegisteredOperation>) -> Vec<&'a RegisteredOperation> {
        if self.tags.is_empty() {
            return operations;
        }
        operations
            .into_iter()
            .filter(|operation| {
                operation
                    .tag()
                    .is_some_and(|tag| self.tags.iter().any(|wanted| wanted == tag))
            })
            .collect()
    }

    /// Whether the operation goes to the queue on this run, and to which queue.
    fn dispatch(&self, operation: &RegisteredOperation) -> runner::Dispatch {
        let asynchronous = if self.force_async {
            true
        } else if self.force_sync {
            false
        } else {
            operation.is_async()
        };
        if asynchronous {
            runner::Dispatch::Async(
                self.queue
                    .clone()
                    .or_else(|| operation.queue().map(ToOwned::to_owned)),
            )
        } else {
            runner::Dispatch::Sync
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
        let targets = operations.target_resolver();
        let central = targets.central();
        let mut central_failed = false;
        targets
            .run(
                &central,
                Box::pin(async {
                    let log = OperationLog::new(targets, &central, &config.table);
                    if !log.is_tracked().await? {
                        console.warn("Central tracking table is missing, run the migrations; central operations skipped.");
                        return Ok(());
                    }
                    for operation in self.tagged(pending(operations, &log, &central, Mode::Automatic).await?) {
                        if !self.run_operation(console, operation, &log, &central, false, outcome).await {
                            central_failed = true;
                            return Ok(());
                        }
                    }
                    outcome.manual_pending += pending(operations, &log, &central, Mode::Manual).await?.len();
                    Ok(())
                }),
            )
            .await?;

        if central_failed {
            console.error("Central operations failed; tenant operations were not run.");
            return Ok(());
        }

        for tenant in tenants {
            let result = targets
                .run(
                    tenant,
                    Box::pin(async {
                        let log = OperationLog::new(targets, tenant, &config.table);
                        if !log.is_tracked().await? {
                            console.warn(format!(
                                "Tenant {} has no tracking table, run its migrations; skipped.",
                                tenant.key()
                            ));
                            return Ok(());
                        }
                        for operation in
                            self.tagged(pending(operations, &log, tenant, Mode::Automatic).await?)
                        {
                            if !self
                                .run_operation(console, operation, &log, tenant, false, outcome)
                                .await
                            {
                                break;
                            }
                        }
                        outcome.manual_pending +=
                            pending(operations, &log, tenant, Mode::Manual).await?.len();
                        Ok(())
                    }),
                )
                .await;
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
            let result = targets
                .run(
                    target,
                    Box::pin(async {
                        let log = OperationLog::new(targets, target, &config.table);
                        let mut rerun = self.rerun;
                        if !rerun && log.has(target, operation.name()).await? {
                            let question = format!(
                                "{} was processed before. Process it again?",
                                label(operation, target)
                            );
                            if self.pretend || !console.confirm(question).default(false).await? {
                                console.line(format!(
                                    "{} ALREADY PROCESSED, use --rerun",
                                    label(operation, target)
                                ));
                                return Ok(());
                            }
                            rerun = true;
                        }
                        self.run_operation(console, operation, &log, target, rerun, outcome)
                            .await;
                        Ok(())
                    }),
                )
                .await;
            if target.is_central() {
                result?;
            } else {
                Self::visit_tenant(console, outcome, target, result);
            }
        }
        Ok(())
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

    /// Run one operation and print how it went; `false` when it failed.
    async fn run_operation(
        &self,
        console: &mut Console,
        operation: &RegisteredOperation,
        log: &OperationLog,
        target: &Target,
        rerun: bool,
        outcome: &mut Outcome,
    ) -> bool {
        let label = label(operation, target);
        if self.pretend {
            console.line(format!("{label} WOULD RUN"));
            return true;
        }
        let dispatch = self.dispatch(operation);
        match runner::process(operation, log, target, rerun, &dispatch, !self.test).await {
            Ok(true) => {
                console.line(match dispatch {
                    runner::Dispatch::Sync => format!("{label} DONE"),
                    runner::Dispatch::Async(_) => format!("{label} DISPATCHED"),
                });
                true
            }
            Ok(false) => {
                console.line(format!("{label} ALREADY PROCESSED by another run"));
                true
            }
            Err(error) => {
                outcome.failed = true;
                console.error(format!("{} [{}]: {error}", operation.name(), target.key()));
                laravel::report(error);
                false
            }
        }
    }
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
            let processed_at = processed.get(operation.name());
            if processed_at.is_some() && self.pending {
                continue;
            }
            rows.push([
                operation.name().to_owned(),
                operation.mode().to_string(),
                target.key().to_owned(),
                processed_at.map_or_else(
                    || "pending".to_owned(),
                    |at| format!("processed {}", at.strftime("%Y-%m-%d %H:%M:%S")),
                ),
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
    /// Only these statuses: pending, processed, disposed.
    filter: Vec<String>,
    /// Restrict the list to these tenants (repeat it, or separate keys with commas).
    #[arg(long, value_delimiter = ',')]
    tenants: Vec<String>,
}

const PENDING: &str = "pending";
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
                .any(|filter| ![PENDING, PROCESSED, DISPOSED].contains(&filter.as_str()))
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
    let at = |time: &laravel::time::Timestamp| time.strftime("%Y-%m-%d %H:%M:%S").to_string();
    let mut disposed: Vec<_> = processed
        .iter()
        .filter(|(name, _)| operations.find(name).is_none())
        .collect();
    disposed.sort();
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
        let status = if processed_at.is_some() {
            PROCESSED
        } else {
            PENDING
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

//! The `operations:process`, `operations:status` and `operations:make` console commands.

use crate::{
    Error, Mode, OperationLog, Operations, OperationsConfig, RegisteredOperation, Target,
    applies_to, pending, runner,
};
use laravel::console::{Command, Commands, Console, clap};
use laravel::time::ToSpan;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Name of the cache lock `operations:process --isolated` takes.
pub const ISOLATION_LOCK: &str = "operations:process";

/// Register the three commands. [`service_provider`](crate::service_provider) calls it; call it
/// yourself only when registering the [`Operations`] service by hand.
pub fn register_commands(commands: &mut Commands) {
    commands
        .add::<ProcessOperations>()
        .add::<OperationsStatus>()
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
}

impl Command for ProcessOperations {
    async fn handle(self, console: &mut Console) -> laravel::Result<u8> {
        let operations = laravel::resolve::<Operations>().await?;
        let config = OperationsConfig::current();
        if !self.isolated {
            return self.process(console, &operations, &config).await;
        }
        let lock = laravel::cache::lock(
            ISOLATION_LOCK,
            i64::from(config.isolation_lock_minutes).minutes(),
        )?;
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
                    for operation in pending(operations, &log, &central, Mode::Automatic).await? {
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
            targets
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
                        for operation in pending(operations, &log, tenant, Mode::Automatic).await? {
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
                .await?;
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
            targets
                .run(
                    target,
                    Box::pin(async {
                        let log = OperationLog::new(targets, target, &config.table);
                        if !self.rerun && log.has(target, operation.name()).await? {
                            console.line(format!(
                                "{} ALREADY PROCESSED, use --rerun",
                                label(operation, target)
                            ));
                            return Ok(());
                        }
                        self.run_operation(console, operation, &log, target, self.rerun, outcome)
                            .await;
                        Ok(())
                    }),
                )
                .await?;
        }
        Ok(())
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
        match runner::run(operation, log, target, rerun).await {
            Ok(true) => {
                console.line(format!("{label} DONE"));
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

/// Create a timestamped one-time operation file.
#[derive(Debug, clap::Parser)]
#[command(name = "operations:make")]
pub struct MakeOperation {
    /// Snake or camel case name of the operation.
    name: String,
}

/// The line `operations:make` inserts new operations before, in the registry file.
pub const REGISTRY_MARKER: &str = "// operations:make";

/// The stub `operations:make` writes; `{{ struct }}` becomes the operation's type name. Publish a
/// copy at `stubs/operation.stub` in the application to customise it.
pub const STUB: &str = include_str!("../stubs/operation.stub");

impl Command for MakeOperation {
    fn handle(self, console: &mut Console) -> impl Future<Output = laravel::Result<u8>> + Send {
        std::future::ready(self.make(console))
    }
}

impl MakeOperation {
    fn make(&self, console: &mut Console) -> laravel::Result<u8> {
        let config = OperationsConfig::current();
        let base_path = laravel::config().app.base_path.clone();
        match make(&base_path, &config, &self.name, laravel::now().timestamp()) {
            Ok(made) => {
                console.info(format!("Operation [{}] created.", made.name));
                if made.registered {
                    console.info(format!("Registered in {}.", made.registry.display()));
                } else {
                    console.warn(format!(
                        "Add \"{}\" to the operations! list (no `{REGISTRY_MARKER}` line found in {}).",
                        made.name,
                        made.registry.display()
                    ));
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
    registry: PathBuf,
    registered: bool,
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
    if studly.starts_with(|character: char| character.is_ascii_digit()) {
        format!("Operation{studly}")
    } else {
        studly
    }
}

fn make(
    base_path: &Path,
    config: &OperationsConfig,
    name: &str,
    now: laravel::time::Timestamp,
) -> laravel::Result<Made> {
    let snake = snake(name);
    if snake.is_empty() {
        return Err(Error::InvalidName(name.to_owned()).into());
    }
    let name = format!("{}_{snake}", now.strftime("%Y_%m_%d_%H%M%S"));
    let directory = resolve(base_path, &config.directory);
    let path = directory.join(format!("{name}.rs"));
    if path.exists() {
        return Err(Error::AlreadyExists(name).into());
    }
    let published = base_path.join("stubs/operation.stub");
    let stub = if published.exists() {
        std::fs::read_to_string(&published)?
    } else {
        STUB.to_owned()
    };
    std::fs::create_dir_all(&directory)?;
    std::fs::write(&path, stub.replace("{{ struct }}", &studly(&snake)))?;

    let registry = resolve(base_path, &config.registry);
    let registered = match std::fs::read_to_string(&registry) {
        Ok(contents) => match contents.find(REGISTRY_MARKER) {
            Some(marker) => {
                let line_start = contents[..marker].rfind('\n').map_or(0, |index| index + 1);
                let indent = &contents[line_start..marker];
                let mut updated = contents[..line_start].to_owned();
                let _ = writeln!(updated, "{indent}\"{name}\",");
                updated.push_str(&contents[line_start..]);
                std::fs::write(&registry, updated)?;
                true
            }
            None => false,
        },
        Err(_) => false,
    };
    Ok(Made {
        name,
        registry,
        registered,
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
    }
}

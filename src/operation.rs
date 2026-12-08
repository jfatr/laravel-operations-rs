//! What an operation is: its scope, its mode, the tenants it is restricted to, how it is
//! dispatched, its tag and its work.

use crate::{BoxFuture, Target};
use laravel::time::{Timestamp, civil, tz};
use std::fmt;
use std::future::Future;
use std::sync::Arc;

/// Where an operation runs: once centrally, or once in each tenant.
///
/// Without tenants ([`SingleDatabaseTargets`](crate::SingleDatabaseTargets)) both run once in
/// the application database.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    /// Once, in the central target.
    Central,
    /// Once in every tenant, or in the tenants [`Operation::tenants`] names.
    Tenant,
}

impl Scope {
    /// The value PHP's `OperationScopeEnum` stores.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Central => "central",
            Self::Tenant => "tenant",
        }
    }
}

/// When an operation runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    /// On every `operations:process`, as part of the deploy.
    Automatic,
    /// Only when `operations:process <name>` names it.
    Manual,
}

impl Mode {
    /// The value recorded in the tracking table's `mode` column.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Automatic => "automatic",
            Self::Manual => "manual",
        }
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A one-time data operation: a backfill, a permission to grant, a seeder that changed.
///
/// The defaults match the PHP stub: a tenant-scoped, automatic operation for every tenant.
///
/// ```
/// use laravel_operations::{Mode, Operation, Scope, Target};
///
/// pub struct FillAcmeBillingAddress;
///
/// impl Operation for FillAcmeBillingAddress {
///     fn scope(&self) -> Scope { Scope::Tenant }
///     fn mode(&self) -> Mode { Mode::Automatic }
///     fn tenants(&self) -> &[&str] { &["acme", "globex"] }
///
///     async fn process(&self, _target: &Target) -> laravel::Result<()> {
///         Ok(())
///     }
/// }
/// ```
pub trait Operation: Send + Sync + 'static {
    /// Central or per tenant. Defaults to [`Scope::Tenant`].
    fn scope(&self) -> Scope {
        Scope::Tenant
    }

    /// Automatic or manual. Defaults to [`Mode::Automatic`].
    fn mode(&self) -> Mode {
        Mode::Automatic
    }

    /// Tenant keys a [`Scope::Tenant`] operation is restricted to; empty means every tenant.
    /// Without tenants, a restricted operation never runs.
    fn tenants(&self) -> &[&str] {
        &[]
    }

    /// Whether `operations:process` pushes the operation to the queue instead of running it, PHP's
    /// `$async`. Defaults to `true`, as in PHP. `--async` and `--sync` override it for a run.
    ///
    /// An asynchronous operation is recorded as a queued run, then its job is pushed; the job
    /// claims the run in the transaction that does the work, so it runs once, and a run whose push
    /// or job failed stays due for the next `operations:process`. Return `false` to run it in the
    /// transaction that records it instead, so a failure leaves neither its changes nor a record
    /// behind.
    fn is_async(&self) -> bool {
        true
    }

    /// The queue an asynchronous run is pushed to, PHP's `$queue`. `"default"` by default, as in
    /// PHP, whatever queue the connection names, so a worker must listen on it
    /// (`queue:work --queue=default`) when the connection's queue is another one. `None` uses the
    /// connection's queue. `--queue` overrides it for a run.
    fn queue(&self) -> Option<&str> {
        Some("default")
    }

    /// A tag `operations:process --tag` filters the deploy run by, PHP's `$tag`. `None` by
    /// default.
    fn tag(&self) -> Option<&str> {
        None
    }

    /// The work. It runs inside the target's context ([`OperationTargets::run`](crate::OperationTargets::run))
    /// and a database transaction, so a failure leaves no partial changes. A synchronous run is
    /// recorded in that transaction; a queued run's job claims its record there, so either way a
    /// failure leaves the operation due.
    fn process(&self, target: &Target) -> impl Future<Output = laravel::Result<()>> + Send;
}

/// The object-safe face of [`Operation`].
pub(crate) trait ErasedOperation: Send + Sync {
    fn scope(&self) -> Scope;
    fn mode(&self) -> Mode;
    fn tenants(&self) -> &[&str];
    fn is_async(&self) -> bool;
    fn queue(&self) -> Option<&str>;
    fn tag(&self) -> Option<&str>;
    fn process<'a>(&'a self, target: &'a Target) -> BoxFuture<'a, laravel::Result<()>>;
}

impl<O: Operation> ErasedOperation for O {
    fn scope(&self) -> Scope {
        Operation::scope(self)
    }

    fn mode(&self) -> Mode {
        Operation::mode(self)
    }

    fn tenants(&self) -> &[&str] {
        Operation::tenants(self)
    }

    fn is_async(&self) -> bool {
        Operation::is_async(self)
    }

    fn queue(&self) -> Option<&str> {
        Operation::queue(self)
    }

    fn tag(&self) -> Option<&str> {
        Operation::tag(self)
    }

    fn process<'a>(&'a self, target: &'a Target) -> BoxFuture<'a, laravel::Result<()>> {
        Box::pin(Operation::process(self, target))
    }
}

/// A registered operation under its name, the file name without `.rs`, such as
/// `2026_10_07_134934_fill_acme_billing_address`. The equivalent of PHP's `OperationFile`.
#[derive(Clone)]
pub struct RegisteredOperation {
    name: String,
    operation: Arc<dyn ErasedOperation>,
}

impl fmt::Debug for RegisteredOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RegisteredOperation")
            .field("name", &self.name)
            .field("scope", &self.scope())
            .field("mode", &self.mode())
            .field("tenants", &self.tenants())
            .field("is_async", &self.is_async())
            .field("queue", &self.queue())
            .field("tag", &self.tag())
            .finish_non_exhaustive()
    }
}

/// Length of the `Y_m_d_His` prefix, as in `2026_10_07_134934`.
const TIMESTAMP_LENGTH: usize = 17;

impl RegisteredOperation {
    pub(crate) fn new(name: impl Into<String>, operation: impl Operation) -> Self {
        Self {
            name: name.into(),
            operation: Arc::new(operation),
        }
    }

    /// The operation's name, as recorded in the tracking table.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// See [`Operation::scope`].
    #[must_use]
    pub fn scope(&self) -> Scope {
        self.operation.scope()
    }

    /// See [`Operation::mode`].
    #[must_use]
    pub fn mode(&self) -> Mode {
        self.operation.mode()
    }

    /// See [`Operation::tenants`].
    #[must_use]
    pub fn tenants(&self) -> &[&str] {
        self.operation.tenants()
    }

    /// See [`Operation::is_async`].
    #[must_use]
    pub fn is_async(&self) -> bool {
        self.operation.is_async()
    }

    /// See [`Operation::queue`].
    #[must_use]
    pub fn queue(&self) -> Option<&str> {
        self.operation.queue()
    }

    /// See [`Operation::tag`].
    #[must_use]
    pub fn tag(&self) -> Option<&str> {
        self.operation.tag()
    }

    /// Whether the operation only runs when named.
    #[must_use]
    pub fn is_manual(&self) -> bool {
        self.mode() == Mode::Manual
    }

    /// Whether the operation runs once centrally.
    #[must_use]
    pub fn is_central(&self) -> bool {
        self.scope() == Scope::Central
    }

    /// When the operation was written, read from its `YYYY_MM_DD_HHMMSS` name prefix in UTC, or
    /// `None` when the name doesn't start with a valid one.
    #[must_use]
    pub fn written_at(&self) -> Option<Timestamp> {
        let prefix = self.name.get(..TIMESTAMP_LENGTH)?;
        let shaped = prefix.bytes().enumerate().all(|(index, byte)| match index {
            4 | 7 | 10 => byte == b'_',
            _ => byte.is_ascii_digit(),
        });
        if !shaped {
            return None;
        }
        civil::DateTime::strptime("%Y_%m_%d_%H%M%S", prefix)
            .ok()?
            .to_zoned_datetime(tz::TimeZone::UTC)
            .ok()
            .map(|written_at| written_at.timestamp())
    }

    /// Whether the operation targets the target, ignoring when the target was created.
    #[must_use]
    pub fn targets(&self, target: &Target) -> bool {
        if target.is_central() {
            return self.is_central()
                || (target.runs_tenant_operations() && self.tenants().is_empty());
        }
        if self.is_central() {
            return false;
        }
        self.tenants().is_empty() || self.tenants().contains(&target.key())
    }

    pub(crate) fn process<'a>(&'a self, target: &'a Target) -> BoxFuture<'a, laravel::Result<()>> {
        self.operation.process(target)
    }
}

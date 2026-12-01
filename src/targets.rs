//! Where operations run: the central target and, with tenancy, one target per tenant.

use crate::{BoxFuture, Error};
use laravel::time::Timestamp;
use std::any::Any;
use std::fmt;
use std::sync::Arc;

/// One place operations run in: the central database, or one tenant.
#[derive(Clone)]
pub struct Target {
    key: String,
    is_central: bool,
    created_at: Option<Timestamp>,
    runs_tenant_operations: bool,
    tenant: Option<Arc<dyn Any + Send + Sync>>,
}

impl fmt::Debug for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Target")
            .field("key", &self.key)
            .field("is_central", &self.is_central)
            .field("created_at", &self.created_at)
            .field("runs_tenant_operations", &self.runs_tenant_operations)
            .field("tenant", &self.tenant.is_some())
            .finish()
    }
}

impl Target {
    /// The key of the central target.
    pub const CENTRAL_KEY: &'static str = "central";

    /// The central target. It only runs central operations; see [`Self::with_tenant_operations`].
    #[must_use]
    pub fn central() -> Self {
        Self {
            key: Self::CENTRAL_KEY.to_owned(),
            is_central: true,
            created_at: None,
            runs_tenant_operations: false,
            tenant: None,
        }
    }

    /// A tenant target under its key, such as the tenant's id or slug.
    #[must_use]
    pub fn tenant(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            is_central: false,
            created_at: None,
            runs_tenant_operations: false,
            tenant: None,
        }
    }

    /// When the tenant was created. A tenant created after an operation was written is skipped
    /// on the bulk run, since its seeders are expected to carry the change.
    #[must_use]
    pub fn created_at(mut self, created_at: Timestamp) -> Self {
        self.created_at = Some(created_at);
        self
    }

    /// Let the central target also run unrestricted tenant operations, for apps without tenants.
    #[must_use]
    pub fn with_tenant_operations(mut self) -> Self {
        self.runs_tenant_operations = true;
        self
    }

    /// Attach the tenant itself, such as the tenancy library's model, for
    /// [`OperationTargets::run`] to initialise.
    #[must_use]
    pub fn with_tenant<T: Any + Send + Sync>(mut self, tenant: T) -> Self {
        self.tenant = Some(Arc::new(tenant));
        self
    }

    /// The target's key: [`Self::CENTRAL_KEY`] or the tenant's.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Whether this is the central target.
    #[must_use]
    pub fn is_central(&self) -> bool {
        self.is_central
    }

    /// When the tenant was created, if known.
    #[must_use]
    pub fn creation(&self) -> Option<Timestamp> {
        self.created_at
    }

    /// Whether the central target also runs tenant operations.
    #[must_use]
    pub fn runs_tenant_operations(&self) -> bool {
        self.runs_tenant_operations
    }

    /// The attached tenant, when it has type `T`.
    #[must_use]
    pub fn tenant_as<T: Any + Send + Sync>(&self) -> Option<&T> {
        self.tenant.as_deref()?.downcast_ref()
    }
}

/// The targets an application runs operations in, the equivalent of PHP's `OperationTargets`.
///
/// Implement it to plug in a tenancy library: list the tenants, and wrap each run in the tenant's
/// context. The methods return boxed futures so the targets can live behind `dyn`.
pub trait OperationTargets: Send + Sync + 'static {
    /// The central target.
    fn central(&self) -> Target;

    /// The tenant targets with the given keys in key order, or every tenant when `keys` is empty.
    ///
    /// # Errors
    ///
    /// Fails with [`Error::UnknownTenants`] when a key matches no tenant.
    fn tenants<'a>(&'a self, keys: &'a [String]) -> BoxFuture<'a, laravel::Result<Vec<Target>>>;

    /// Run `work` inside the target's context and leave the context afterwards.
    ///
    /// # Errors
    ///
    /// Returns the error of `work`, or of entering or leaving the context.
    fn run<'a>(
        &'a self,
        target: &'a Target,
        work: BoxFuture<'a, laravel::Result<()>>,
    ) -> BoxFuture<'a, laravel::Result<()>>;

    /// The tracking table of the target, qualified when the target needs it (for example
    /// `tenant_acme.one_time_operations` with one PostgreSQL schema per tenant). `table` is the
    /// configured name.
    fn tracking_table(&self, _target: &Target, table: &str) -> String {
        table.to_owned()
    }
}

/// No tenants: everything runs once in the application database. The default.
#[derive(Debug, Clone, Copy, Default)]
pub struct SingleDatabaseTargets;

impl OperationTargets for SingleDatabaseTargets {
    fn central(&self) -> Target {
        Target::central().with_tenant_operations()
    }

    fn tenants<'a>(&'a self, keys: &'a [String]) -> BoxFuture<'a, laravel::Result<Vec<Target>>> {
        Box::pin(async move {
            if keys.is_empty() {
                Ok(Vec::new())
            } else {
                Err(Error::UnknownTenants(keys.to_vec()).into())
            }
        })
    }

    fn run<'a>(
        &'a self,
        _target: &'a Target,
        work: BoxFuture<'a, laravel::Result<()>>,
    ) -> BoxFuture<'a, laravel::Result<()>> {
        work
    }
}

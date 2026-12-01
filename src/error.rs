//! The package's errors. They travel inside [`laravel::Error`]; recover them with
//! `error.downcast_ref::<laravel_operations::Error>()`.

/// Why a command refused to run or an operation could not be found.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// No operation is registered under that name.
    #[error("Operation \"{0}\" does not exist.")]
    UnknownOperation(String),
    /// Some tenant keys match no tenant.
    #[error("Unknown tenant(s): {}.", .0.join(", "))]
    UnknownTenants(Vec<String>),
    /// `--tenants` was given an empty key.
    #[error("--tenants needs a tenant key; leave it out to target every tenant.")]
    EmptyTenantKey,
    /// A central operation was named together with `--tenants`.
    #[error("Operation \"{0}\" runs centrally and takes no --tenants.")]
    CentralWithTenants(String),
    /// A manual tenant operation was named without `--tenants`.
    #[error("Operation \"{0}\" is manual: name its tenants with --tenants.")]
    ManualWithoutTenants(String),
    /// A named operation does not target some of the given tenants.
    #[error("Operation \"{0}\" does not apply to tenant(s): {tenants}.", tenants = .1.join(", "))]
    NotApplicable(String, Vec<String>),
    /// `operations:make` would overwrite an existing file.
    #[error("Operation \"{0}\" already exists.")]
    AlreadyExists(String),
    /// `operations:make` got a name with nothing usable in it.
    #[error("Operation name \"{0}\" has no letters or digits.")]
    InvalidName(String),
    /// Another `operations:process --isolated` holds the lock.
    #[error("Another operations:process run is in progress; try again once it finishes.")]
    Locked,
}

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
    /// The registry's `operations!` names an absolute directory, which the macro can't include.
    #[error("The operations! directory \"{0}\" must be relative to the crate's Cargo.toml.")]
    AbsoluteRegistryDirectory(String),
    /// The registry's `operations!` directory string uses escapes, which aren't interpreted.
    #[error("Write the operations! directory \"{0}\" as a plain string, without escapes.")]
    EscapedRegistryDirectory(String),
    /// `--isolated` was asked for with a cache store whose lock each process keeps on its own:
    /// the chosen store and the store that holds its locks (its first store, for a failover).
    #[error(
        "operations:process --isolated needs a cache store shared by every process; \"{0}\" keeps its locks in \"{1}\", which is not (set OPERATIONS_ISOLATION_STORE or CACHE_STORE to a database or redis store)."
    )]
    IsolationNeedsSharedStore(String, String),
    /// `--isolated` names, directly or through a failover store, a cache store that isn't configured.
    #[error(
        "operations:process --isolated: no cache store is named \"{0}\"; check OPERATIONS_ISOLATION_STORE and CACHE_STORE."
    )]
    UnknownIsolationStore(String),
    /// `--tag` was given an empty tag.
    #[error("Abort! Do not provide empty tags!")]
    EmptyTag,
    /// `--sync` and `--async` were both given.
    #[error("Abort! Process either with --sync or --async.")]
    SyncAndAsync,
    /// `operations:show` got a filter other than `pending`, `processed` or `disposed`.
    #[error("Given filter is not valid. Allowed filters: pending|processed|disposed")]
    InvalidFilter,
    /// Another `operations:process --isolated` holds the lock.
    #[error("Another operations:process run is in progress; try again once it finishes.")]
    Locked,
}

//! The `operations` configuration section, the equivalent of `config/operations.php`.

use laravel::config::Env;

/// Settings of the package. Set the section in `with_config`, or let the provider read it from
/// the environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationsConfig {
    /// Directory `operations:make` writes to when the registry has no `operations!("<dir>" => ...)`
    /// invocation to read it from; relative to the application root unless absolute.
    /// `OPERATIONS_DIRECTORY`, `database/operations` by default.
    pub directory: String,
    /// The file holding the application's [`operations!`](crate::operations) list, relative to
    /// the application root unless absolute. `operations:make` adds new operations to it, before
    /// the `// operations:make` line. `OPERATIONS_REGISTRY`, `src/operations.rs` by default.
    pub registry: String,
    /// Name of the tracking table. `OPERATIONS_TABLE`, `one_time_operations` by default.
    pub table: String,
    /// The cache store `operations:process --isolated` takes its lock in; `None` uses the default
    /// store. It must be shared by every process (database, redis): a `memory` store is refused.
    /// `OPERATIONS_ISOLATION_STORE`, unset by default.
    pub isolation_store: Option<String>,
    /// How long `operations:process --isolated` holds its lock.
    /// `OPERATIONS_ISOLATION_LOCK_MINUTES`, 15 by default.
    pub isolation_lock_minutes: u32,
}

impl Default for OperationsConfig {
    fn default() -> Self {
        Self {
            directory: "database/operations".into(),
            registry: "src/operations.rs".into(),
            table: "one_time_operations".into(),
            isolation_store: None,
            isolation_lock_minutes: 15,
        }
    }
}

impl OperationsConfig {
    /// Read the settings from the environment, falling back to the defaults.
    #[must_use]
    pub fn from_env(env: &Env) -> Self {
        let defaults = Self::default();
        Self {
            directory: env
                .get("OPERATIONS_DIRECTORY")
                .unwrap_or(defaults.directory),
            registry: env.get("OPERATIONS_REGISTRY").unwrap_or(defaults.registry),
            table: env.get("OPERATIONS_TABLE").unwrap_or(defaults.table),
            isolation_store: env.get("OPERATIONS_ISOLATION_STORE"),
            isolation_lock_minutes: env
                .get("OPERATIONS_ISOLATION_LOCK_MINUTES")
                .unwrap_or(defaults.isolation_lock_minutes),
        }
    }

    /// The configuration of the running application, or the defaults outside one.
    #[must_use]
    pub fn current() -> Self {
        if laravel::context::Context::current().is_none() {
            return Self::default();
        }
        laravel::config().get::<Self>().cloned().unwrap_or_default()
    }
}

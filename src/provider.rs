//! The service provider, the equivalent of PHP's `OperationsServiceProvider`.

use crate::{Operations, OperationsConfig, register_commands};
use laravel::config::{Config, Env};
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;

/// Registers the application's [`Operations`], the `operations` configuration section (read from
/// the environment unless the application sets it) and the `operations:*` commands.
///
/// The tracking table's migration stays application-owned: see [`migrate`](crate::migrate).
#[derive(Debug)]
pub struct OperationsServiceProvider {
    operations: Operations,
}

/// The provider for the application's operations.
///
/// ```ignore
/// laravel::Application::configure()
///     .with_providers(|providers| {
///         providers.add(laravel_operations::service_provider(crate::operations::all()));
///     })
/// ```
#[must_use]
pub fn service_provider(operations: Operations) -> OperationsServiceProvider {
    OperationsServiceProvider { operations }
}

impl ServiceProvider for OperationsServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        if config.get::<OperationsConfig>().is_none() {
            config.set(OperationsConfig::from_env(env));
        }
    }

    fn register(&self, app: &mut Registrar) {
        app.instance(self.operations.clone());
        register_commands(app.commands());
    }
}

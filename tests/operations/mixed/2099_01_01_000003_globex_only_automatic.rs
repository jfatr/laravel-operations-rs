use laravel_operations::{Mode, Operation, Scope, Target};

pub struct GlobexOnlyAutomatic;

impl Operation for GlobexOnlyAutomatic {
    fn scope(&self) -> Scope {
        Scope::Tenant
    }

    fn mode(&self) -> Mode {
        Mode::Automatic
    }

    fn tenants(&self) -> &[&str] {
        &["globex"]
    }

    fn is_async(&self) -> bool {
        false
    }

    async fn process(&self, target: &Target) -> laravel::Result<()> {
        crate::support::record("globex_only_automatic", target).await
    }
}

pub fn operation() -> GlobexOnlyAutomatic {
    GlobexOnlyAutomatic
}

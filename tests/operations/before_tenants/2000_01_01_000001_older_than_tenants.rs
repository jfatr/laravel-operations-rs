use laravel_operations::{Mode, Operation, Scope, Target};

pub struct OlderThanTenants;

impl Operation for OlderThanTenants {
    fn scope(&self) -> Scope {
        Scope::Tenant
    }

    fn mode(&self) -> Mode {
        Mode::Automatic
    }

    fn tenants(&self) -> &[&str] {
        &[]
    }

    fn is_async(&self) -> bool {
        false
    }

    async fn process(&self, target: &Target) -> laravel::Result<()> {
        crate::support::record("older_than_tenants", target).await
    }
}

pub fn operation() -> OlderThanTenants {
    OlderThanTenants
}

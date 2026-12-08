use laravel_operations::{Mode, Operation, Scope, Target};

pub struct TenantAutomatic;

impl Operation for TenantAutomatic {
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
        crate::support::record("tenant_automatic", target).await
    }
}

pub fn operation() -> TenantAutomatic {
    TenantAutomatic
}

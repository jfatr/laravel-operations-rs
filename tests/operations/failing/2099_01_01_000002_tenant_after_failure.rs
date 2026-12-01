use laravel_operations::{Mode, Operation, Scope, Target};

pub struct TenantAfterFailure;

impl Operation for TenantAfterFailure {
    fn scope(&self) -> Scope {
        Scope::Tenant
    }

    fn mode(&self) -> Mode {
        Mode::Automatic
    }

    fn tenants(&self) -> &[&str] {
        &[]
    }

    async fn process(&self, target: &Target) -> laravel::Result<()> {
        crate::support::record("tenant_after_failure", target).await
    }
}

pub fn operation() -> TenantAfterFailure {
    TenantAfterFailure
}

use laravel_operations::{Mode, Operation, Scope, Target};

pub struct TenantFailing;

impl Operation for TenantFailing {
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
        crate::support::record("tenant_failing", target).await?;
        crate::support::write_widget("half-done").await?;
        Err(laravel::Error::msg("Operation exploded."))
    }
}

pub fn operation() -> TenantFailing {
    TenantFailing
}

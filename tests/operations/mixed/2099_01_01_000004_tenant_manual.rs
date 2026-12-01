use laravel_operations::{Mode, Operation, Scope, Target};

pub struct TenantManual;

impl Operation for TenantManual {
    fn scope(&self) -> Scope {
        Scope::Tenant
    }

    fn mode(&self) -> Mode {
        Mode::Manual
    }

    fn tenants(&self) -> &[&str] {
        &[]
    }

    async fn process(&self, target: &Target) -> laravel::Result<()> {
        crate::support::record("tenant_manual", target).await
    }
}

pub fn operation() -> TenantManual {
    TenantManual
}

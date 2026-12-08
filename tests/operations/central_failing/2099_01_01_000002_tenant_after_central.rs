use laravel_operations::{Operation, Target};

pub struct TenantAfterCentral;

impl Operation for TenantAfterCentral {
    fn is_async(&self) -> bool {
        false
    }

    async fn process(&self, target: &Target) -> laravel::Result<()> {
        crate::support::record("tenant_after_central", target).await
    }
}

pub fn operation() -> TenantAfterCentral {
    TenantAfterCentral
}

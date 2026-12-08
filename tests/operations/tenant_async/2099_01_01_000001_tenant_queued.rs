use laravel_operations::{Operation, Target};

pub struct TenantQueued;

impl Operation for TenantQueued {
    async fn process(&self, target: &Target) -> laravel::Result<()> {
        crate::support::record("tenant_queued", target).await
    }
}

pub fn operation() -> TenantQueued {
    TenantQueued
}

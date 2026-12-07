use laravel_operations::{Operation, Scope, Target};

pub struct ReportsAsync;

impl Operation for ReportsAsync {
    fn scope(&self) -> Scope {
        Scope::Central
    }

    fn is_async(&self) -> bool {
        true
    }

    fn queue(&self) -> Option<&str> {
        Some("reports")
    }

    fn tag(&self) -> Option<&str> {
        Some("reports")
    }

    async fn process(&self, target: &Target) -> laravel::Result<()> {
        crate::support::record("reports_async", target).await
    }
}

pub fn operation() -> ReportsAsync {
    ReportsAsync
}

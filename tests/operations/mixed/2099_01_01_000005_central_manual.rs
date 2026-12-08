use laravel_operations::{Mode, Operation, Scope, Target};

pub struct CentralManual;

impl Operation for CentralManual {
    fn scope(&self) -> Scope {
        Scope::Central
    }

    fn mode(&self) -> Mode {
        Mode::Manual
    }

    fn tenants(&self) -> &[&str] {
        &[]
    }

    fn is_async(&self) -> bool {
        false
    }

    async fn process(&self, target: &Target) -> laravel::Result<()> {
        crate::support::record("central_manual", target).await
    }
}

pub fn operation() -> CentralManual {
    CentralManual
}

use laravel_operations::{Mode, Operation, Scope, Target};

pub struct CentralAutomatic;

impl Operation for CentralAutomatic {
    fn scope(&self) -> Scope {
        Scope::Central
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
        crate::support::record("central_automatic", target).await
    }
}

pub fn operation() -> CentralAutomatic {
    CentralAutomatic
}

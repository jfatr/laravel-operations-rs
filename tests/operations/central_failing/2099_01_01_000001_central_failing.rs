use laravel_operations::{Operation, Scope, Target};

pub struct CentralFailing;

impl Operation for CentralFailing {
    fn scope(&self) -> Scope {
        Scope::Central
    }

    async fn process(&self, target: &Target) -> laravel::Result<()> {
        crate::support::record("central_failing", target).await?;
        Err(laravel::Error::msg("Central exploded."))
    }
}

pub fn operation() -> CentralFailing {
    CentralFailing
}

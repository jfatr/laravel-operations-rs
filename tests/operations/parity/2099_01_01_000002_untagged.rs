use laravel_operations::{Operation, Scope, Target};

pub struct Untagged;

impl Operation for Untagged {
    fn scope(&self) -> Scope {
        Scope::Central
    }

    async fn process(&self, target: &Target) -> laravel::Result<()> {
        crate::support::record("untagged", target).await
    }
}

pub fn operation() -> Untagged {
    Untagged
}

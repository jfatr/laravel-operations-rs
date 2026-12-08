use laravel_operations::{Operation, Scope, Target};

pub struct Untagged;

impl Operation for Untagged {
    fn scope(&self) -> Scope {
        Scope::Central
    }

    fn is_async(&self) -> bool {
        false
    }

    async fn process(&self, target: &Target) -> laravel::Result<()> {
        crate::support::record("untagged", target).await
    }
}

pub fn operation() -> Untagged {
    Untagged
}

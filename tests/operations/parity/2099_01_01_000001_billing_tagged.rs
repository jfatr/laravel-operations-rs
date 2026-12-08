use laravel_operations::{Operation, Scope, Target};

pub struct BillingTagged;

impl Operation for BillingTagged {
    fn scope(&self) -> Scope {
        Scope::Central
    }

    fn tag(&self) -> Option<&str> {
        Some("billing")
    }

    fn is_async(&self) -> bool {
        false
    }

    async fn process(&self, target: &Target) -> laravel::Result<()> {
        crate::support::record("billing_tagged", target).await
    }
}

pub fn operation() -> BillingTagged {
    BillingTagged
}

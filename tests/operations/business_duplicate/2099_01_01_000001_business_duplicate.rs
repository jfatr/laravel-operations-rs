use laravel_operations::{Operation, Target};

pub struct BusinessDuplicate;

impl Operation for BusinessDuplicate {
    async fn process(&self, target: &Target) -> laravel::Result<()> {
        crate::support::record("business_duplicate", target).await?;
        crate::support::write_widget("twice").await?;
        crate::support::write_widget("twice").await
    }
}

pub fn operation() -> BusinessDuplicate {
    BusinessDuplicate
}

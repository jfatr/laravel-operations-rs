//! The "tenant created after the operation was written" rule, compared on full instants as the
//! PHP package's `OperationRunner::appliesTo` does.

// The fixture's `process` has nothing to await yet; pedantic clippy flags that.
#![allow(clippy::unused_async_trait_impl)]

use laravel::time::Timestamp;
use laravel_operations::{Operation, Operations, Target, applies_to};

struct Backfill;

impl Operation for Backfill {
    async fn process(&self, _target: &Target) -> laravel::Result<()> {
        Ok(())
    }
}

fn tenant_created_at(instant: &str) -> Target {
    Target::tenant("acme").created_at(instant.parse::<Timestamp>().unwrap())
}

#[test]
fn a_tenant_created_a_fraction_of_a_second_after_the_operation_is_skipped() {
    let operations = Operations::new().add("2026_12_01_120000_backfill", Backfill);
    let operation = &operations.all()[0];

    assert!(applies_to(
        operation,
        &tenant_created_at("2026-12-01T12:00:00Z"),
        false
    ));
    assert!(!applies_to(
        operation,
        &tenant_created_at("2026-12-01T12:00:00.5Z"),
        false
    ));
}

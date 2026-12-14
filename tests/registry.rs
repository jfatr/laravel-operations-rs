//! Registry ordering, replacement and lookup.

#![allow(clippy::unused_async_trait_impl)]

use laravel_operations::{Operation, Operations, RegisteredOperation, Target};

struct Tagged(&'static str);

impl Operation for Tagged {
    fn tag(&self) -> Option<&str> {
        Some(self.0)
    }

    async fn process(&self, _target: &Target) -> laravel::Result<()> {
        Ok(())
    }
}

#[test]
fn replacing_an_operation_preserves_order_and_normalized_lookup() {
    let registry = Operations::new()
        .add("middle", Tagged("old"))
        .add("last", Tagged("a"))
        .add("start", Tagged("b"))
        .add("middle", Tagged("new"));

    let names: Vec<_> = registry
        .all()
        .iter()
        .map(RegisteredOperation::name)
        .collect();
    assert_eq!(names, ["last", "middle", "start"]);
    for name in ["middle", "folder/middle.rs", r"folder\middle.rs"] {
        assert_eq!(registry.find(name).unwrap().tag(), Some("new"));
    }
    assert!(registry.find("missing").is_none());
}

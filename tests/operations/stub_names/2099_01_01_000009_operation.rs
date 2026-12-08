// A one-time operation, run once per target by `operations:process` and recorded in the
// tracking table. Comments here must be `//`: the file is included by `operations!`.
// The crate is imported under a module name so no type it exports can clash with this one, and
// the struct has braces so its name can't shadow a value such as `Ok`.
use laravel_operations as operations;

pub struct Operation {}

impl operations::Operation for Operation {
    fn scope(&self) -> operations::Scope {
        operations::Scope::Tenant
    }

    fn mode(&self) -> operations::Mode {
        operations::Mode::Automatic
    }

    fn tenants(&self) -> &[&str] {
        &[]
    }

    fn is_async(&self) -> bool {
        true
    }

    fn queue(&self) -> ::core::option::Option<&str> {
        ::core::option::Option::Some("default")
    }

    fn tag(&self) -> ::core::option::Option<&str> {
        None
    }

    async fn process(&self, _target: &operations::Target) -> laravel::Result<()> {
        Ok(())
    }
}

pub fn operation() -> Operation {
    Operation {}
}

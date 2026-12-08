//! One-time data operations for [Laravel for Rust](https://crates.io/crates/laravel-rust),
//! tracked like migrations: a port of `timokoerber/laravel-one-time-operations`.
//!
//! An operation is a type implementing [`Operation`], kept in its own timestamped file such as
//! `database/operations/2026_10_07_134934_fill_acme_billing_address.rs` and compiled in with
//! [`operations!`]. `operations:process` runs the pending automatic ones on each deploy, once per
//! [`Target`] (central, or each tenant), recording every run in the tracking table: a synchronous
//! run in the same transaction as its changes, a queued one before its job is pushed, which then
//! claims it so it runs once. Manual operations run only when named. Plug a tenancy library in
//! by implementing [`OperationTargets`].
//!
//! See the README for installation and the commands.

mod commands;
mod config;
mod error;
mod job;
mod log;
mod operation;
mod provider;
mod registry;
mod registry_source;
mod runner;
mod targets;

pub use commands::{
    ESSENTIAL_STUB, ISOLATION_LOCK, MakeOperation, OperationsStatus, ProcessOperations,
    REGISTRY_MARKER, STUB, ShowOperations, register_commands,
};
pub use config::OperationsConfig;
pub use error::Error;
pub use job::ProcessOperationJob;
pub use log::{OperationLog, Record, migrate, upgrade_to_0_3};
pub use operation::{Mode, Operation, RegisteredOperation, Scope};
pub use provider::{OperationsServiceProvider, service_provider};
pub use registry::Operations;
pub use runner::{Due, applies_to, due, pending, record, run, run_claimed, run_unrecorded};
pub use targets::{OperationTargets, SingleDatabaseTargets, Target};

/// A boxed, sendable future, as [`OperationTargets`] takes and returns.
pub type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// Compile a directory of operation files into [`Operations`].
///
/// The directory is relative to the crate's `Cargo.toml`. Each name is a file in it without `.rs`;
/// the file defines a `pub fn operation() -> impl Operation`, as `operations:make` writes it.
/// Keep the `// operations:make` line inside the list so the command can add new operations.
///
/// ```ignore
/// // src/operations.rs
/// pub fn all() -> laravel_operations::Operations {
///     laravel_operations::operations!("database/operations" => [
///         "2026_10_07_134934_fill_acme_billing_address",
///         "2026_10_08_123214_set_globex_invoice_prefix",
///         // operations:make
///     ])
/// }
/// ```
///
/// Each file is included in a module of its own, so its items don't clash with the other files'.
/// Included files can't have inner attributes or `//!` comments.
#[macro_export]
macro_rules! operations {
    ($directory:literal => [$($name:literal),* $(,)?]) => {{
        let operations = $crate::Operations::new();
        $(
            let operations = operations.add($name, {
                mod operation_file {
                    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $directory, "/", $name, ".rs"));
                }
                operation_file::operation()
            });
        )*
        operations
    }};
}

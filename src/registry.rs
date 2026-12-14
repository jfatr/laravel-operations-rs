//! The application's operations and targets, the service the commands resolve.

use crate::{Operation, OperationTargets, RegisteredOperation, SingleDatabaseTargets};
use std::fmt;
use std::sync::Arc;

/// Every operation of the application, ordered by name, and the targets they run in.
///
/// Build it with [`operations!`](crate::operations) or by hand, then hand it to
/// [`service_provider`](crate::service_provider).
#[derive(Clone)]
pub struct Operations {
    operations: Vec<RegisteredOperation>,
    targets: Arc<dyn OperationTargets>,
}

impl fmt::Debug for Operations {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Operations")
            .field("operations", &self.operations)
            .finish_non_exhaustive()
    }
}

impl Default for Operations {
    fn default() -> Self {
        Self::new()
    }
}

impl Operations {
    /// No operations, running in [`SingleDatabaseTargets`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            operations: Vec::new(),
            targets: Arc::new(SingleDatabaseTargets),
        }
    }

    /// Register an operation under its name, the file name without `.rs`. A second operation
    /// with the same name replaces the first.
    #[must_use]
    pub fn add(mut self, name: impl Into<String>, operation: impl Operation) -> Self {
        let operation = RegisteredOperation::new(name, operation);
        match self.index(operation.name()) {
            Ok(index) => self.operations[index] = operation,
            Err(index) => self.operations.insert(index, operation),
        }
        self
    }

    /// Run the operations in these targets instead of [`SingleDatabaseTargets`].
    #[must_use]
    pub fn targets(mut self, targets: impl OperationTargets) -> Self {
        self.targets = Arc::new(targets);
        self
    }

    /// Every operation, ordered by name.
    #[must_use]
    pub fn all(&self) -> &[RegisteredOperation] {
        &self.operations
    }

    /// The operation with that name. A path or a `.rs` extension is ignored, as in
    /// `database/operations/2026_10_07_134934_fill.rs`.
    #[must_use]
    pub fn find(&self, name: &str) -> Option<&RegisteredOperation> {
        self.index(normalize(name))
            .ok()
            .map(|index| &self.operations[index])
    }

    fn index(&self, name: &str) -> Result<usize, usize> {
        self.operations
            .binary_search_by(|operation| operation.name().cmp(name))
    }

    /// The targets operations run in.
    #[must_use]
    pub fn target_resolver(&self) -> &dyn OperationTargets {
        &*self.targets
    }
}

/// The bare operation name of a name, a file name or a path.
pub(crate) fn normalize(name: &str) -> &str {
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
    name.strip_suffix(".rs").unwrap_or(name)
}

mod graph;
pub(crate) use graph::{TargetedUpdate, resolve_incremental, resolve_targeted};
pub(crate) mod solve;
pub(crate) mod version_requirement;

pub use graph::{DependencyGraph, GraphResolutionError, ResolvedPackage, resolve_dependency_graph};
pub use solve::{ResolutionError, resolve_versions};
pub use version_requirement::{VersionRequirement, VersionRequirementError};

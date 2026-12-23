//! Project management and process execution for the C++ package manager CLI.

/// Managed CMake builds.
pub mod build;
/// Command-line argument handling and diagnostics.
pub mod cli;
/// Direct reference resolution in a local Git repository.
pub mod git_source;
/// Direct execution of external build tools.
pub mod process;
/// Project discovery, scaffolding, and dependency editing.
pub mod project;

/// Package metadata and index providers.
pub mod registry;
/// Dependency graph resolution and version constraints.
pub mod resolver;
/// Package sources and acquisition policies.
pub mod sources;

mod toml_fields;

pub use build::toolchain;
pub use cli::error as cli_error;
pub use project::{lockfile, manifest};

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

use self::manifest::Manifest;

pub(crate) mod config;
mod discovery;
mod error;
pub(crate) mod overrides;
pub(crate) mod profile;
mod scaffold;
mod update;
pub(crate) mod workspace;

pub(crate) use update::{incremental, update};

/// Reading, checking, and writing the project's Git lockfile.
pub mod lockfile;
/// Parsing and validation of package manifests.
pub mod manifest;

pub use discovery::find_project;
pub use error::ProjectError;
pub use manifest::{add_dependency, remove_dependency};
pub use scaffold::{create_project, init_project};
pub use update::UpdateError as LocalUpdateError;
pub use update::{UpdateError, update_local_lockfile, update_lockfile};

// Keep existing project imports available to callers.
pub use crate::registry as index;
pub use crate::resolver::{
    DependencyGraph, GraphResolutionError, ResolvedPackage, VersionRequirement,
    VersionRequirementError, resolve_dependency_graph,
};
pub use crate::sources::LockedSource as LockedLocalSource;
pub use crate::sources::LockedSourceError as LockedLocalError;
pub use crate::sources::{
    LockedSource, LockedSourceAccess, LockedSourceError, PackageSource, UpdateSources,
    locked_local_sources, locked_sources,
};

/// A project located on disk with its validated manifest.
#[derive(Debug)]
pub struct Project {
    /// The canonical directory containing the manifest.
    pub root: PathBuf,
    pub manifest: Manifest,
}

fn package_name(name: &OsStr) -> Result<&str, ProjectError> {
    name.to_str()
        .filter(|name| manifest::valid_package_name(name))
        .ok_or_else(|| ProjectError::InvalidName(name.to_owned()))
}

fn inspect_error(path: &Path, source: io::Error) -> ProjectError {
    ProjectError::Inspect {
        path: path.to_owned(),
        source,
    }
}

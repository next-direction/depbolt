use std::error::Error;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use crate::git_source::GitResolutionError;
use crate::git_source::cache::GitCacheError;
use crate::resolver::{self, GraphResolutionError};
use crate::sources::{UpdateSources, acquire::AcquireError};

use super::lockfile::{LOCKFILE_FILE_NAME, Lockfile, LockfileError, LockfileMode};
use super::{LockedSourceError, ProjectError};

/// Explicitly resolves the local and public HTTPS dependency graph and writes schema 2 through 8.
///
/// Pins each resolved commit under `cache_root` and returns the absolute lockfile path.
/// On a project, resolution, cache or write error, the previous lockfile is preserved.
pub fn update_lockfile(start: &Path, cache_root: &Path) -> Result<PathBuf, UpdateError> {
    update(
        start,
        cache_root,
        None,
        UpdateSources::LocalAndHttps,
        LockfileMode::Write,
    )
}

/// Explicitly resolves the trusted local dependency graph and writes schema 2 through 6.
///
/// Searches from `start` and accepts only trusted local repositories specified by relative
/// paths and live local package directories. Reads current Git references and pins the resulting commits under `cache_root`.
/// Returns the absolute lockfile path on success. Returns an error on an invalid input or
/// failed resolution, cache request, or write. On failure, this operation does not replace the
/// lockfile; already cached objects may remain. Does not build packages or use the network.
pub fn update_local_lockfile(start: &Path, cache_root: &Path) -> Result<PathBuf, UpdateError> {
    update(
        start,
        cache_root,
        None,
        UpdateSources::LocalOnly,
        LockfileMode::Write,
    )
}

pub(crate) fn update(
    start: &Path,
    cache_root: &Path,
    name: Option<&str>,
    sources: UpdateSources,
    mode: LockfileMode,
) -> Result<PathBuf, UpdateError> {
    let project = super::find_project(start).map_err(UpdateError::Project)?;
    let path = project.root.join(LOCKFILE_FILE_NAME);
    let lockfile = if name.is_some() || mode == LockfileMode::Verify {
        project.checked_lockfile().map_err(UpdateError::Locked)?
    } else {
        Lockfile::read(&project.root).map_err(UpdateError::Lockfile)?
    };

    if mode == LockfileMode::Verify && lockfile.is_none() {
        return Err(UpdateError::Locked(LockedSourceError::Missing(path)));
    }

    let graph = if let Some(name) = name {
        let lockfile = lockfile
            .as_ref()
            .filter(|lock| lock.packages().contains_key(name))
            .ok_or_else(|| UpdateError::UnknownPackage(name.to_owned()))?;
        let target = resolver::TargetedUpdate { name, lockfile };
        resolver::resolve_targeted(&project, cache_root, target, sources)?
    } else {
        resolver::resolve_dependency_graph(&project, cache_root, sources)?
    };

    Lockfile::apply_graph(&project.root, &project.manifest, &graph, mode)
        .map_err(UpdateError::Lockfile)?;
    Ok(path)
}

pub(crate) fn incremental(start: &Path, cache: &Path) -> Result<PathBuf, UpdateError> {
    let project = super::find_project(start).map_err(UpdateError::Project)?;
    let previous = Lockfile::read(&project.root).map_err(UpdateError::Lockfile)?;
    let graph = resolver::resolve_incremental(&project, cache, previous.as_ref())?;

    if let Some(lock) = previous {
        for (name, selected) in &graph {
            if let Some(old) = lock.packages().get(name)
                && old.source != selected.source
            {
                return Err(UpdateError::Incremental(name.clone()));
            }
        }
    }

    Lockfile::apply_graph(
        &project.root,
        &project.manifest,
        &graph,
        LockfileMode::Write,
    )
    .map_err(UpdateError::Lockfile)?;
    Ok(project.root.join(LOCKFILE_FILE_NAME))
}

/// A failure during explicit dependency resolution.
#[derive(Debug)]
#[non_exhaustive]
pub enum UpdateError {
    Project(ProjectError),
    Locked(LockedSourceError),
    Incremental(String),
    UnknownPackage(String),
    Lockfile(LockfileError),
    Graph(GraphResolutionError),
    Source {
        dependency: String,
        location: String,
        source: io::Error,
    },
    Resolve(GitResolutionError),
    Cache {
        dependency: String,
        source: GitCacheError,
    },
}

impl fmt::Display for UpdateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Locked(error) => write!(formatter, "{error}"),
            Self::Incremental(name) => {
                write!(formatter, "{name}: source changed, run a full update")
            }
            Self::UnknownPackage(name) => {
                write!(formatter, "package {name:?} is not in depbolt.lock")
            }
            Self::Project(error) => write!(formatter, "{error}"),
            Self::Lockfile(error) => write!(formatter, "{error}"),
            Self::Graph(error) => write!(formatter, "{error}"),
            Self::Source {
                dependency, source, ..
            } => {
                write!(formatter, "dependency {dependency:?}, Git source: {source}")
            }
            Self::Resolve(error) => write!(formatter, "{error}"),
            Self::Cache { dependency, source } => {
                write!(formatter, "dependency {dependency:?}: {source}")
            }
        }
    }
}

impl Error for UpdateError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(match self {
            Self::Locked(error) => error,
            Self::UnknownPackage(_) | Self::Incremental(_) => return None,
            Self::Project(error) => error,
            Self::Lockfile(error) => error,
            Self::Graph(error) => error,
            Self::Source { source, .. } => source,
            Self::Resolve(error) => error,
            Self::Cache { source, .. } => source,
        })
    }
}

impl From<GraphResolutionError> for UpdateError {
    fn from(error: GraphResolutionError) -> Self {
        // Keep the existing public error variants for direct Git dependencies.
        match error.into_acquisition_error() {
            Ok(AcquireError::Source {
                dependency,
                location,
                source,
            }) => Self::Source {
                dependency,
                location,
                source,
            },
            Ok(AcquireError::Cache { dependency, source }) => Self::Cache { dependency, source },
            Ok(AcquireError::Resolve(error)) => Self::Resolve(error),
            Err(error) => Self::Graph(error),
        }
    }
}

use std::error::Error;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use crate::git_source::cache::{self, Acquisition, GitCacheError, HttpsAcquisition};
use crate::git_source::source::GitSource;
use crate::git_source::{self, GitResolutionError};
use crate::project::manifest::{GitDependency, GitReference};

use super::PackageSource;

/// Source transports permitted during explicit dependency resolution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateSources {
    LocalOnly,
    LocalAndHttps,
    /// Read local sources normally, but only use cached HTTPS references and objects.
    Offline,
}

impl UpdateSources {
    fn https(self) -> io::Result<HttpsAcquisition> {
        match self {
            Self::Offline => Ok(HttpsAcquisition::Offline),
            Self::LocalAndHttps => Ok(HttpsAcquisition::AllowHttps),
            Self::LocalOnly => Err(io::Error::other(
                "HTTPS acquisition is unavailable in this operation",
            )),
        }
    }
}

pub(crate) fn direct_git(
    root: &Path,
    cache_root: &Path,
    name: &str,
    request: &GitDependency,
    allowed: UpdateSources,
) -> io::Result<(PackageSource, PathBuf)> {
    let source = match allowed {
        UpdateSources::LocalOnly => {
            super::local_source_path(root, &request.git).map(|path| GitSource::Local(path.into()))
        }
        UpdateSources::LocalAndHttps | UpdateSources::Offline => {
            GitSource::parse(root, &request.git)
        }
    }
    .map_err(|source| {
        io::Error::other(AcquireError::Source {
            dependency: name.to_owned(),
            location: request.git.clone(),
            source,
        })
    })?;
    let git = source.relative_location(root)?;
    let (directory, commit) =
        acquire_reference(cache_root, name, &source, &request.reference, allowed)
            .map_err(io::Error::other)?;
    Ok((PackageSource::Git { git, commit }, directory))
}

fn acquire_reference(
    cache_root: &Path,
    name: &str,
    source: &GitSource<'_>,
    reference: &GitReference,
    allowed: UpdateSources,
) -> Result<(PathBuf, String), AcquireError> {
    let cache_error = |source| AcquireError::Cache {
        dependency: name.to_owned(),
        source,
    };

    match source {
        GitSource::Local(path) => {
            let commit =
                git_source::resolve_commit(path, name, reference).map_err(AcquireError::Resolve)?;
            let repository =
                cache::ensure_local_commit(cache_root, path, &commit, Acquisition::AllowLocal)
                    .map_err(cache_error)?;
            Ok((repository, commit))
        }
        GitSource::Https(url) => {
            let access = allowed.https().map_err(|source| AcquireError::Source {
                dependency: name.to_owned(),
                location: url.to_string(),
                source,
            })?;
            cache::resolve_https_commit(cache_root, url, reference, access).map_err(cache_error)
        }
    }
}

/// A failure while acquiring a direct Git dependency.
#[derive(Debug)]
pub(crate) enum AcquireError {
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

impl fmt::Display for AcquireError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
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

impl Error for AcquireError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(match self {
            Self::Source { source, .. } => source,
            Self::Resolve(error) => error,
            Self::Cache { source, .. } => source,
        })
    }
}

pub(crate) fn acquire_selected(
    root: &Path,
    cache_root: &Path,
    selection: &PackageSource,
    allowed: UpdateSources,
) -> io::Result<PathBuf> {
    match selection {
        PackageSource::Zot { .. } => Err(io::Error::other("Zot requires a registry pin")),
        PackageSource::Path(location) => super::path_directory(root, location),
        PackageSource::Git { git, commit } => match GitSource::parse(root, git)? {
            GitSource::Local(path) => {
                cache::ensure_local_commit(cache_root, &path, commit, Acquisition::AllowLocal)
                    .map_err(io::Error::other)
            }
            GitSource::Https(url) => {
                cache::ensure_https_commit(cache_root, url, commit, allowed.https()?)
                    .map_err(io::Error::other)
            }
        },
    }
}

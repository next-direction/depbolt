use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use crate::git_source::cache::{self, Acquisition, GitCacheError, HttpsAcquisition};
use crate::git_source::source::GitSource;
use crate::git_source::{self, PackageManifestError};
use crate::project::lockfile::{
    LOCKFILE_FILE_NAME, LockedPackage, Lockfile, LockfileError, LockfileMismatch,
};
use crate::project::{self, Project, ProjectError};

use super::PackageSource;
use crate::manifest::features;

/// A checked source selection, its directory, and its outgoing dependency edges.
#[derive(Debug)]
#[non_exhaustive]
pub struct LockedSource {
    pub(crate) release: Option<crate::registry::event::Event>,
    pub(crate) linkage: crate::manifest::Linkage,
    pub(crate) plan: features::Plan,
    /// Bare Git cache, live local package directory or Zot repository cache.
    pub directory: PathBuf,
    pub source: PackageSource,
    pub dependencies: Vec<String>,
}

impl LockedSource {
    /// Returns the path of the verified compressed archive for a Zot source.
    pub fn archive(&self) -> Option<PathBuf> {
        match &self.source {
            PackageSource::Zot { archive_digest, .. } => {
                Some(self.directory.join(&archive_digest[7..]))
            }
            _ => None,
        }
    }
}

/// Whether missing locked objects may be obtained from their declared sources.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockedSourceAccess {
    Offline,
    AllowFetch,
}

enum SourcePolicy {
    LocalOnly(Acquisition),
    LocalAndHttps(LockedSourceAccess),
}

/// Finds a project and obtains the complete locked graph of Zot, Git and path dependencies.
///
/// Checks the lockfile against the manifest before accessing the cache and validates every
/// package against metadata in its pinned release, commit or live package directory. With `Offline`, remote and Git
/// origins are never accessed. This operation does not re-resolve refs, check out files,
/// or write `depbolt.lock`. Returns an error on an invalid project, a missing or stale required
/// lockfile, inconsistent package metadata, an unsupported source, or a cache error. A project
/// without dependencies may omit the lockfile.
pub fn locked_sources(
    start: &Path,
    cache_root: &Path,
    access: LockedSourceAccess,
) -> Result<BTreeMap<String, LockedSource>, LockedSourceError> {
    obtain_locked_sources(
        start,
        cache_root,
        SourcePolicy::LocalAndHttps(access),
        Scope::All,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    All,
    Production,
}

pub(crate) fn build_sources(
    start: &Path,
    cache_root: &Path,
    scope: Scope,
) -> Result<BTreeMap<String, LockedSource>, LockedSourceError> {
    obtain_locked_sources(
        start,
        cache_root,
        SourcePolicy::LocalAndHttps(LockedSourceAccess::Offline),
        scope,
    )
}

/// Finds the project from `start` and obtains its locked local Git and path packages.
///
/// Validates the lockfile against the manifest before accessing the cache. Only trusted local
/// sources are supported. `acquisition` controls whether a missing commit may be obtained from
/// the source. Never resolves the current tag or branch, checks out files, or writes `depbolt.lock`.
/// Returns an error for an invalid project, a missing or stale required lockfile, an unsupported
/// source, or a cache failure. A project with no dependencies may omit the lockfile.
pub fn locked_local_sources(
    start: &Path,
    cache_root: &Path,
    acquisition: Acquisition,
) -> Result<BTreeMap<String, LockedSource>, LockedSourceError> {
    obtain_locked_sources(
        start,
        cache_root,
        SourcePolicy::LocalOnly(acquisition),
        Scope::All,
    )
}

impl Project {
    pub(crate) fn checked_lockfile(&self) -> Result<Option<Lockfile>, LockedSourceError> {
        let Some(lockfile) = Lockfile::read(&self.root).map_err(LockedSourceError::Lockfile)?
        else {
            return if self.manifest.dependencies.is_empty() {
                Ok(None)
            } else {
                Err(LockedSourceError::Missing(
                    self.root.join(LOCKFILE_FILE_NAME),
                ))
            };
        };
        lockfile
            .check_manifest(&self.manifest)
            .map_err(LockedSourceError::Stale)?;

        lockfile
            .check_registries(&self.root)
            .map_err(LockedSourceError::Lockfile)?;

        Ok(Some(lockfile))
    }
}

fn obtain_locked_sources(
    start: &Path,
    cache_root: &Path,
    policy: SourcePolicy,
    scope: Scope,
) -> Result<BTreeMap<String, LockedSource>, LockedSourceError> {
    let project = project::find_project(start).map_err(LockedSourceError::Project)?;
    let Some(lockfile) = project.checked_lockfile()? else {
        return Ok(BTreeMap::new());
    };

    let (local_access, https_access) = match policy {
        SourcePolicy::LocalOnly(acquisition) => (acquisition, None),
        SourcePolicy::LocalAndHttps(LockedSourceAccess::Offline) => {
            (Acquisition::Offline, Some(HttpsAcquisition::Offline))
        }
        SourcePolicy::LocalAndHttps(LockedSourceAccess::AllowFetch) => {
            (Acquisition::AllowLocal, Some(HttpsAcquisition::AllowHttps))
        }
    };

    let mut clients = BTreeMap::new();
    let mut security = None;
    let mut development = super::DevelopmentVersions::default();

    let selected =
        |name: &str| scope == Scope::All || !project.manifest.dev_dependencies.contains_key(name);

    for (name, request) in &project.manifest.dependencies {
        if selected(name) && lockfile.packages()[name].registry.is_none() {
            development.require(name, request);
        }
    }

    let mut sources = BTreeMap::new();
    let mut incoming = lockfile
        .incoming()
        .map_err(|error| LockedSourceError::GraphMismatch {
            dependency: project.manifest.name.clone(),
            reason: error.to_string(),
        })?;
    // Check each parent's metadata before acquiring the children it declares.
    let mut pending: Vec<_> = project
        .manifest
        .dependencies
        .keys()
        .filter(|name| selected(name))
        .rev()
        .map(String::as_str)
        .collect();
    while let Some(name) = pending.pop() {
        if sources.contains_key(name) {
            continue;
        }
        let package = &lockfile.packages()[name];
        let source_error = |source| LockedSourceError::Source {
            dependency: name.to_owned(),
            location: package.source.location().to_owned(),
            source,
        };
        let request = incoming.remove(name).expect("reachable package");
        let linkage = request.linkage;
        let mut release = None;
        let directory = match &package.source {
            PackageSource::Zot {
                repository,
                manifest_digest,
                archive_digest,
            } => {
                let pin = package.registry.as_ref().expect("validated Zot package");
                let SourcePolicy::LocalAndHttps(access) = policy else {
                    return Err(source_error(io::Error::other(
                        "Zot requires HTTPS source access",
                    )));
                };

                use std::collections::btree_map::Entry;
                let client = match clients.entry(&pin.index) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => entry.insert(
                        crate::registry::ZotClient::for_locked(&pin.index, cache_root, access)
                            .map_err(source_error)?,
                    ),
                };
                let name = name.parse().map_err(source_error)?;
                let (layer, event) = client
                    .locked_release(
                        &name,
                        manifest_digest,
                        archive_digest,
                        pin,
                        &package.plan,
                        request.clone(),
                    )
                    .map_err(source_error)?;
                if security.is_none() {
                    security = Some(
                        project::config::read_config(&project.root.join(".depbolt/config.toml"))
                            .map_err(source_error)?
                            .security,
                    );
                }

                client
                    .check_age(
                        security.as_ref().expect("loaded security"),
                        &name,
                        manifest_digest,
                    )
                    .map_err(source_error)?;
                release = Some(event);
                client.archive(&name, &layer).map_err(source_error)?;
                crate::registry::repository_cache(cache_root, repository)
            }
            PackageSource::Path(path) => {
                super::path_directory(&project.root, path).map_err(source_error)?
            }
            PackageSource::Git { git, commit } => {
                let source = if https_access.is_some() {
                    GitSource::parse(&project.root, git)
                } else {
                    super::local_source_path(&project.root, git)
                        .map(|path| GitSource::Local(path.into()))
                }
                .map_err(source_error)?;
                match &source {
                    GitSource::Local(path) => {
                        cache::ensure_local_commit(cache_root, path, commit, local_access)
                    }
                    GitSource::Https(url) => cache::ensure_https_commit(
                        cache_root,
                        url,
                        commit,
                        https_access.expect("HTTPS sources require HTTPS access policy"),
                    ),
                }
                .map_err(|source| LockedSourceError::Cache {
                    dependency: name.to_owned(),
                    source,
                })?
            }
        };
        validate_metadata(
            &project,
            &lockfile,
            name,
            package,
            &directory,
            request,
            &mut development,
        )?;
        pending.extend(package.dependencies.iter().rev().map(String::as_str));
        sources.insert(
            name.to_owned(),
            LockedSource {
                release,
                linkage,
                plan: package.plan.clone(),
                directory,
                source: package.source.clone(),
                dependencies: package.dependencies.clone(),
            },
        );
    }
    development
        .check()
        .map_err(|e| LockedSourceError::GraphMismatch {
            dependency: project.manifest.name,
            reason: e.to_string(),
        })?;
    Ok(sources)
}

fn validate_metadata(
    project: &Project,
    lockfile: &Lockfile,
    name: &str,
    package: &LockedPackage,
    directory: &Path,
    requested: features::Request,
    development: &mut super::DevelopmentVersions,
) -> Result<(), LockedSourceError> {
    let root = &project.root;
    let manifest = match &package.source {
        PackageSource::Zot { .. } => return Ok(()),
        PackageSource::Git { commit, .. } => git_source::package_manifest::read_manifest(
            directory,
            name,
            commit,
            package.registry.as_ref().map(|pin| (pin, &package.plan)),
        )
        .map_err(LockedSourceError::Metadata)?,
        PackageSource::Path(path) => {
            super::read_path_manifest(root, directory, name).map_err(|source| {
                LockedSourceError::Source {
                    dependency: name.to_owned(),
                    location: path.to_owned(),
                    source,
                }
            })?
        }
    };
    let mismatch = |reason: String| LockedSourceError::GraphMismatch {
        dependency: name.to_owned(),
        reason,
    };
    requested
        .linkage
        .check(
            manifest
                .as_ref()
                .map(|m| &m.build)
                .or_else(|| project.manifest.adapters.get(name)),
        )
        .map_err(|error| mismatch(error.to_string()))?;
    if package.registry.is_none() {
        development
            .record(name, manifest.as_ref())
            .map_err(|e| mismatch(e.to_string()))?;
    }

    let (spec, mut requirements) = manifest
        .map(|m| (m.features, m.dependencies))
        .unwrap_or_default();
    let (plan, inactive) = spec
        .select(requested)
        .map_err(|error| mismatch(error.to_string()))?;

    if plan != package.plan {
        return Err(mismatch(
            "locked features or CMake options differ from package metadata or linkage changed"
                .into(),
        ));
    }

    if package.registry.is_some() {
        return Ok(());
    }

    requirements.retain(|child, _| !inactive.contains(child));

    if !requirements.keys().eq(package.dependencies.iter()) {
        return Err(mismatch(format!(
            "locked dependencies {:?} differ from package metadata {:?}",
            package.dependencies,
            requirements.keys().collect::<Vec<_>>()
        )));
    }
    for (child, request) in requirements {
        let selected = &lockfile.packages()[&child];
        if let Some(pin) = &selected.registry {
            super::check_member_edge(project, name, &package.source, &child, &request, pin)
                .map_err(|error| mismatch(error.to_string()))?;
            continue;
        }

        development.require(&child, &request);
        let requested_source = super::child_selection(root, &package.source, &child, &request)
            .map_err(|error| mismatch(format!("dependency {child:?}: {error}")))?;
        if requested_source != selected.source {
            return Err(mismatch(format!(
                "dependency {child:?} requires {requested_source}, but lockfile selects {}",
                selected.source
            )));
        }
    }
    Ok(())
}

/// A failure to use an existing resolution for a project.
#[derive(Debug)]
#[non_exhaustive]
pub enum LockedSourceError {
    Project(ProjectError),
    Lockfile(LockfileError),
    Missing(PathBuf),
    Stale(LockfileMismatch),
    Metadata(PackageManifestError),
    GraphMismatch {
        dependency: String,
        reason: String,
    },
    Source {
        dependency: String,
        location: String,
        source: io::Error,
    },
    Cache {
        dependency: String,
        source: GitCacheError,
    },
}

impl fmt::Display for LockedSourceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Project(error) => write!(formatter, "{error}"),
            Self::Lockfile(error) => write!(formatter, "{error}"),
            Self::Missing(path) => write!(formatter, "{} is missing; run update", path.display()),
            Self::Stale(error) => write!(
                formatter,
                "{LOCKFILE_FILE_NAME} does not match the manifest: {error}; run update"
            ),
            Self::Metadata(error) => write!(formatter, "{error}"),
            Self::GraphMismatch { dependency, reason } => write!(
                formatter,
                "{LOCKFILE_FILE_NAME}, dependency {dependency:?}: {reason}; run update"
            ),
            Self::Source {
                dependency, source, ..
            } => {
                write!(formatter, "dependency {dependency:?}, source: {source}")
            }
            Self::Cache { dependency, source } => {
                write!(formatter, "dependency {dependency:?}: {source}")
            }
        }
    }
}

impl Error for LockedSourceError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(match self {
            Self::Project(error) => error,
            Self::Lockfile(error) => error,
            Self::Missing(_) | Self::GraphMismatch { .. } => return None,
            Self::Metadata(error) => error,
            Self::Stale(error) => error,
            Self::Source { source, .. } => source,
            Self::Cache { source, .. } => source,
        })
    }
}

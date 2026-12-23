use std::env;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::git_source::source::GitSource;
use crate::project::manifest::{Dependency, GitReference, MANIFEST_FILE_NAME, Manifest};

pub(crate) mod acquire;
pub(crate) mod locked;

pub use acquire::UpdateSources;
pub use locked::{
    LockedSource, LockedSourceAccess, LockedSourceError, locked_local_sources, locked_sources,
};

pub(crate) fn cache_root() -> Option<PathBuf> {
    let absolute_env_path = |key| {
        env::var_os(key)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };

    absolute_env_path("XDG_CACHE_HOME")
        .or_else(|| absolute_env_path("HOME").map(|home| home.join(".cache")))
        .map(|base| base.join("depbolt"))
}

/// An immutable Zot release, selected Git revision or mutable path.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PackageSource {
    /// Qualified repository URL and both immutable SHA-256 references.
    Zot {
        repository: String,
        manifest_digest: String,
        archive_digest: String,
    },
    Git {
        git: String,
        commit: String,
    },
    Path(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum SourceKind {
    Zot,
    Git,
    Path,
}

impl PackageSource {
    /// Returns the Zot repository, Git location or the project-relative package path.
    pub fn location(&self) -> &str {
        match self {
            Self::Zot { repository, .. } => repository,
            Self::Git { git, .. } => git,
            Self::Path(path) => path,
        }
    }

    /// Returns the selected Git commit. Mutable path packages have no commit.
    pub fn commit(&self) -> Option<&str> {
        match self {
            Self::Git { commit, .. } => Some(commit),
            Self::Path(_) | Self::Zot { .. } => None,
        }
    }

    pub(crate) fn identity(&self) -> (SourceKind, &str) {
        match self {
            Self::Zot { repository, .. } => (SourceKind::Zot, repository),
            Self::Git { git, .. } => (SourceKind::Git, git),
            Self::Path(path) => (SourceKind::Path, path),
        }
    }
}

impl fmt::Display for PackageSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Zot {
                repository,
                manifest_digest,
                ..
            } => write!(formatter, "{repository}@{manifest_digest}"),
            Self::Git { git, commit } => write!(formatter, "{git} at {commit}"),
            Self::Path(path) => write!(formatter, "path {path}"),
        }
    }
}

pub(crate) fn path_directory(base: &Path, path: &str) -> io::Result<PathBuf> {
    match GitSource::parse(base, path)? {
        GitSource::Local(directory) => Ok(directory.into_owned()),
        GitSource::Https(_) => Err(io::Error::other("expected a relative package path")),
    }
}

pub(crate) fn relative_path(root: &Path, directory: &Path) -> io::Result<String> {
    GitSource::Local(directory.into()).relative_location(root)
}

pub(crate) fn child_selection(
    root: &Path,
    parent: &PackageSource,
    name: &str,
    request: &Dependency,
) -> io::Result<PackageSource> {
    match request {
        Dependency::Registry { registry, .. }
            if registry == crate::registry::DEFAULT_REGISTRY
                && matches!(parent, PackageSource::Path(_)) =>
        {
            configured_source(root, name)
        }
        Dependency::Registry { .. } => Err(io::Error::other(
            "registry dependencies in Git or path packages are not yet supported",
        )),
        Dependency::Path(path) => {
            let PackageSource::Path(parent_path) = parent else {
                return Err(io::Error::other(
                    "a Git package may not require a path dependency",
                ));
            };
            let base = path_directory(root, parent_path)?;
            let directory = path_directory(&base, path)?;
            Ok(PackageSource::Path(relative_path(root, &directory)?))
        }
        Dependency::Git(request) => {
            let source = match parent {
                PackageSource::Zot { .. } => {
                    return Err(io::Error::other("Zot packages cannot require Git"));
                }
                PackageSource::Path(path) => {
                    GitSource::parse(&path_directory(root, path)?, &request.git)?
                }
                PackageSource::Git { git, .. } => {
                    GitSource::parse(root, git)?.parse_dependency(&request.git)?
                }
            };
            let GitReference::Commit(commit) = &request.reference else {
                return Err(io::Error::other("expected an exact commit requirement"));
            };
            Ok(PackageSource::Git {
                git: source.relative_location(root)?,
                commit: commit.to_ascii_lowercase(),
            })
        }
    }
}

pub(crate) fn read_path_manifest(
    root: &Path,
    directory: &Path,
    name: &str,
) -> io::Result<Option<Manifest>> {
    if directory == root {
        return Err(io::Error::other(
            "a path dependency cannot select the project root",
        ));
    }
    let canonical = fs::canonicalize(directory).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("path dependency {}: {error}", directory.display()),
        )
    })?;
    if canonical != directory || !canonical.is_dir() {
        return Err(io::Error::other(format!(
            "expected a package directory without symbolic links: {}",
            directory.display()
        )));
    }

    let path = directory.join(MANIFEST_FILE_NAME);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => {
            return Err(io::Error::other(format!(
                "{} must be a regular file",
                path.display()
            )));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let manifest = Manifest::read(directory).map_err(io::Error::other)?;

    if !manifest.adapters.is_empty() {
        return Err(io::Error::other(
            "adapters are only supported in the root manifest",
        ));
    }

    if manifest.name != name {
        return Err(io::Error::other(format!(
            "{}: package.name {:?} does not match the requested name {name:?}",
            path.display(),
            manifest.name
        )));
    }
    Ok(Some(manifest))
}

fn local_source_path(root: &Path, location: &str) -> io::Result<PathBuf> {
    match GitSource::parse(root, location)? {
        GitSource::Local(path) => Ok(path.into_owned()),
        GitSource::Https(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a relative repository path; HTTPS acquisition is unavailable in this operation",
        )),
    }
}

pub(crate) fn configured_source(root: &Path, name: &str) -> io::Result<PackageSource> {
    let settings = crate::project::config::read_config(&root.join(".depbolt/config.toml"))?;
    let request = settings.local.get(name).ok_or_else(|| {
        io::Error::other(format!(
            "registry dependency {name} requires a local override in the root project"
        ))
    })?;
    development_source(root, request)
}

pub(crate) fn development_source(root: &Path, request: &Dependency) -> io::Result<PackageSource> {
    match request {
        Dependency::Path(path) => {
            let directory = path_directory(root, path)?;
            Ok(PackageSource::Path(relative_path(root, &directory)?))
        }
        Dependency::Git(request) => {
            let GitReference::Commit(commit) = &request.reference else {
                return Err(io::Error::other("expected an exact override commit"));
            };

            Ok(PackageSource::Git {
                git: GitSource::parse(root, &request.git)?.relative_location(root)?,
                commit: commit.to_ascii_lowercase(),
            })
        }
        Dependency::Registry { .. } => Err(io::Error::other("expected a Git or path override")),
    }
}

#[derive(Default)]
pub(crate) struct DevelopmentVersions {
    requirements: Vec<(String, crate::resolver::VersionRequirement)>,
    versions: std::collections::BTreeMap<String, semver::Version>,
}

impl DevelopmentVersions {
    pub fn require(&mut self, name: &str, request: &Dependency) {
        if let Dependency::Registry { version, .. } = request {
            self.requirements.push((name.to_owned(), version.clone()));
        }
    }

    pub fn record(&mut self, name: &str, manifest: Option<&Manifest>) -> io::Result<()> {
        if name.contains('/') {
            let manifest = manifest.ok_or_else(|| {
                io::Error::other(format!("local override for {name} requires depbolt.toml"))
            })?;
            self.versions
                .insert(name.to_owned(), manifest.version.clone());
        }

        Ok(())
    }

    pub fn check(&self) -> io::Result<()> {
        for (name, requirement) in &self.requirements {
            if !self
                .versions
                .get(name)
                .is_some_and(|version| requirement.matches(version))
            {
                return Err(io::Error::other(format!(
                    "local override for {name} does not match version {requirement}"
                )));
            }
        }

        Ok(())
    }
}

pub(crate) fn check_member_edge(
    project: &crate::project::Project,
    parent_name: &str,
    parent: &PackageSource,
    name: &str,
    request: &Dependency,
    pin: &crate::registry::RegistryPin,
) -> io::Result<()> {
    use crate::project::{config, overrides};
    let root = &project.root;
    let settings = config::read_config(&root.join(".depbolt/config.toml"))?;
    let bindings = overrides::bind(
        root,
        &settings.registries,
        project.manifest.overrides.iter(),
    )?;

    if let PackageSource::Path(path) = parent
        && settings.members.get(parent_name) == Some(path)
        && let Dependency::Registry { registry, version } = request
        && !settings.uses_member(name, registry, &bindings)
        && (!settings.local.contains_key(name) || settings.members.contains_key(name))
        && name.contains('/')
    {
        let origin = overrides::location(root, &settings.registries, registry, name)?;

        if overrides::effective(&bindings, name, &origin) == pin.index
            && version.matches(&pin.version)
        {
            return Ok(());
        }
    }

    Err(io::Error::other(format!(
        "registry dependency {name} does not match the workspace requirement from {parent_name}"
    )))
}

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use crate::git_source;
use crate::git_source::source::GitSource;
use crate::manifest::features;
use crate::project::Project;
use crate::project::lockfile::Lockfile;
use crate::project::manifest::{Dependency, GitDependency, GitReference};
use crate::registry::{IndexId, RegistryPin, ReleaseSource};
use crate::sources::acquire::{self, AcquireError};
use crate::sources::{self, PackageSource, SourceKind, UpdateSources};

/// A selected package and its outgoing edges. Local locations are relative to the project root.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ResolvedPackage {
    pub(crate) plan: features::Plan,
    pub source: PackageSource,
    /// Registry selection for an indexed release.
    pub registry: Option<RegistryPin>,
    /// Bare Git cache, live local package directory or Zot repository cache.
    pub directory: PathBuf,
    pub dependencies: Vec<String>,
}

/// All packages reachable from the root, indexed by their unique package names.
pub type DependencyGraph = BTreeMap<String, ResolvedPackage>;

/// A graph resolution failure with the path from the root to the failing requirement.
#[derive(Debug)]
pub struct GraphResolutionError {
    path: String,
    problem: io::Error,
}

impl GraphResolutionError {
    pub(crate) fn into_acquisition_error(self) -> Result<AcquireError, Self> {
        self.problem
            .downcast::<AcquireError>()
            .map_err(|problem| Self {
                path: self.path,
                problem,
            })
    }
}

impl fmt::Display for GraphResolutionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.path, self.problem)
    }
}

impl Error for GraphResolutionError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.problem)
    }
}

/// Resolves all reachable registry, Git and path packages, pins Git commits, and returns their dependency graph.
///
/// Direct Git refs are explicitly resolved again. Transitive Git requirements must specify exact commits.
/// Source paths are interpreted relative to their declaring local packages. HTTPS parents
/// may request only HTTPS sources. Conflicts, cycles, and acquisition or metadata errors abort
/// resolution. Cached objects may remain on failure. This operation does not write a lockfile.
pub fn resolve_dependency_graph(
    project: &Project,
    cache_root: &Path,
    sources: UpdateSources,
) -> Result<DependencyGraph, GraphResolutionError> {
    Resolver::new(project, cache_root, sources).resolve()
}

#[derive(Clone, Copy)]
pub(crate) struct TargetedUpdate<'a> {
    pub name: &'a str,
    pub lockfile: &'a Lockfile,
}

pub(crate) fn resolve_targeted(
    project: &Project,
    cache_root: &Path,
    target: TargetedUpdate<'_>,
    sources: UpdateSources,
) -> Result<DependencyGraph, GraphResolutionError> {
    let mut resolver = Resolver::new(project, cache_root, sources);
    resolver.target = Some(target);
    resolver.resolve()
}

pub(crate) fn resolve_incremental(
    project: &Project,
    cache_root: &Path,
    lockfile: Option<&Lockfile>,
) -> Result<DependencyGraph, GraphResolutionError> {
    let mut resolver = Resolver::new(project, cache_root, UpdateSources::Offline);
    resolver.incremental = lockfile;
    resolver.resolve()
}

struct IndexedFeatures {
    spec: features::Spec,
    inactive: BTreeMap<String, super::VersionRequirement>,
}

struct Resolver<'a> {
    incremental: Option<&'a Lockfile>,
    target: Option<TargetedUpdate<'a>>,
    project: &'a Project,
    cache_root: &'a Path,
    sources: UpdateSources,
    packages: DependencyGraph,
    origins: BTreeMap<String, String>,
    names_by_source: BTreeMap<(SourceKind, String), String>,
    active: Vec<String>,
    complete: BTreeSet<String>,
    requested: features::Requests,
    indexed: BTreeMap<String, IndexedFeatures>,
    development: sources::DevelopmentVersions,
}

enum Step {
    Visit(String),
    Require(String, Dependency, features::Request),
    Finish(String),
}

impl<'a> Resolver<'a> {
    fn new(project: &'a Project, cache_root: &'a Path, sources: UpdateSources) -> Self {
        Self {
            project,
            incremental: None,
            target: None,
            cache_root,
            sources,
            packages: BTreeMap::new(),
            origins: BTreeMap::new(),
            names_by_source: BTreeMap::new(),
            active: vec![project.manifest.name.clone()],
            complete: BTreeSet::new(),
            requested: features::Requests::new(),
            indexed: BTreeMap::new(),
            development: Default::default(),
        }
    }

    fn select_registry_packages(&mut self) -> Result<(), GraphResolutionError> {
        let remote = crate::registry::remote::loader(Some(self.cache_root));
        let load = |url: &str, name: &crate::registry::QualifiedPackageName| {
            if let Some(lock) = self.incremental {
                let key = name.to_string();
                let previous = lock.packages().get(&key).ok_or_else(|| {
                    io::Error::other("no locked release available, run update online")
                })?;
                let PackageSource::Zot {
                    repository,
                    manifest_digest,
                    archive_digest,
                } = &previous.source
                else {
                    return Err(io::Error::other("source changed, run update online"));
                };

                if repository != &format!("{url}/{name}") {
                    return Err(io::Error::other("registry changed, run update online"));
                }

                let client = crate::registry::ZotClient::for_locked(
                    url,
                    self.cache_root,
                    sources::LockedSourceAccess::Offline,
                )?;
                let (layer, event, index) =
                    client.pinned_index(name, manifest_digest, archive_digest)?;

                if previous
                    .registry
                    .as_ref()
                    .is_none_or(|pin| pin.index != url || pin.version != event.version)
                {
                    return Err(io::Error::other(
                        "locked registry or version differs from signed release",
                    ));
                }

                client.archive(name, &layer)?;
                return Ok(index);
            }

            if self.sources != UpdateSources::LocalAndHttps {
                return Err(io::Error::other(
                    "remote registry resolution requires network access",
                ));
            }

            remote(url, name)
        };
        let releases = self
            .project
            .resolve_registry_releases(self.target, &load)
            .map_err(|error| failure(&self.project.manifest.name, io::Error::other(error)))?;

        let mut by_name = BTreeMap::new();

        for (id, (_, release)) in &releases {
            let ReleaseSource::Git { git, .. } = &release.source else {
                continue;
            };

            if let Some((previous, _)) = by_name.insert(&id.name, (&id.index, git)) {
                return Err(failure(
                    &self.path_to(&id.name),
                    io::Error::other(format!(
                        "name conflict between registry indexes {previous:?} and {:?} after overrides",
                        id.index
                    )),
                ));
            }
        }

        // Enforce transport boundaries before acquiring any registry source.
        for (id, (_, release)) in &releases {
            let IndexId::Local(index) = &id.index else {
                continue;
            };

            if matches!(
                GitSource::parse(index, by_name[&id.name].1),
                Ok(GitSource::Https(_))
            ) {
                for child in release.dependencies.keys() {
                    GitSource::parse_https(by_name[child].1).map_err(|error| {
                        failure(
                            &self.path_to(&id.name),
                            io::Error::other(format!(
                                "an HTTPS package may only require HTTPS sources: {child}: {error}"
                            )),
                        )
                    })?;
                }
            }
        }

        for (id, (version, release)) in releases {
            let name = id.name;
            let path = self.path_to(&name);
            self.check_root_name(&name, &path)?;
            let root = &self.project.root;
            let (location, source) = match (id.index, release.source) {
                (IndexId::Local(index), ReleaseSource::Git { git, commit }) => {
                    let location = sources::relative_path(root, &index)
                        .map_err(|error| failure(&path, error))?;
                    let git = GitSource::parse(&index, &git)
                        .and_then(|source| source.relative_location(root))
                        .map_err(|error| failure(&path, error))?;
                    (
                        location,
                        PackageSource::Git {
                            git,
                            commit: commit.to_ascii_lowercase(),
                        },
                    )
                }
                (
                    IndexId::Remote(index),
                    ReleaseSource::Zot {
                        manifest_digest,
                        archive_digest,
                    },
                ) => (
                    index.to_string(),
                    PackageSource::Zot {
                        repository: format!("{index}/{name}"),
                        manifest_digest,
                        archive_digest,
                    },
                ),
                _ => return Err(failure(&path, io::Error::other("registry source mismatch"))),
            };

            if let Some(target) = self.target
                && name != target.name
                && let Some(previous) = target.lockfile.packages().get(&name)
                && let Some(pin) = &previous.registry
                && pin.index == location
                && pin.version == version
                && (previous.source != source
                    || pin.requirements.iter().any(|(child, version)| {
                        release
                            .dependencies
                            .get(child)
                            .or_else(|| release.inactive.get(child))
                            != Some(version)
                    })
                    || release.dependencies.keys().any(|child| {
                        !pin.requirements.contains_key(child)
                            && !release.features.optional.contains(child)
                    }))
            {
                return Err(failure(
                    &path,
                    io::Error::other(format!(
                        "registry release {name} {version} changed since it was locked"
                    )),
                ));
            }

            self.check_selection(&name, &source, &path)?;
            let directory = if let PackageSource::Zot { repository, .. } = &source {
                crate::registry::repository_cache(self.cache_root, repository)
            } else {
                acquire::acquire_selected(root, self.cache_root, &source, self.sources)
                    .map_err(|error| failure(&path, error))?
            };
            let pin = RegistryPin {
                index: location,
                version,
                registries: release
                    .registries
                    .into_iter()
                    .filter(|(child, _)| release.dependencies.contains_key(child))
                    .collect(),
                requirements: release.dependencies,
            };
            self.insert(&name, source, directory, path, Some(pin));
            self.indexed.insert(
                name.clone(),
                IndexedFeatures {
                    spec: release.features,
                    inactive: release.inactive,
                },
            );
            self.packages.get_mut(&name).expect("just inserted").plan = release.plan;
        }

        Ok(())
    }

    fn resolve(mut self) -> Result<DependencyGraph, GraphResolutionError> {
        self.select_registry_packages()?;

        for name in self.project.manifest.dependencies.keys() {
            self.requested.insert(
                name.clone(),
                features::request(&self.project.manifest.features.requests, name),
            );
        }

        for (parent, package) in &self.packages {
            let pin = package
                .registry
                .as_ref()
                .expect("only registry packages selected");

            for child in pin.requirements.keys() {
                features::merge(
                    &mut self.requested,
                    child,
                    features::request(&package.plan.requests, child),
                )
                .map_err(|error| failure(&self.path_to(parent), error))?;
            }
        }

        for (name, request) in &self.project.manifest.dependencies {
            let path = self.path_to(name);
            self.check_root_name(name, &path)?;

            let (selection, directory) = match request {
                Dependency::Registry { .. } if self.packages.contains_key(name) => continue,
                Dependency::Registry { .. } => {
                    let source = sources::configured_source(&self.project.root, name)
                        .map_err(|e| failure(&path, e))?;
                    let directory = acquire::acquire_selected(
                        &self.project.root,
                        self.cache_root,
                        &source,
                        self.sources,
                    )
                    .map_err(|e| failure(&path, e))?;
                    self.development.require(name, request);
                    (source, directory)
                }

                Dependency::Path(location) => {
                    let directory = sources::path_directory(&self.project.root, location)
                        .map_err(|error| failure(&path, error))?;
                    let location = sources::relative_path(&self.project.root, &directory)
                        .map_err(|error| failure(&path, error))?;
                    (PackageSource::Path(location), directory)
                }

                Dependency::Git(request) => {
                    let pinned;

                    let request = if let Some(target) = self.target
                        && target.name != name
                    {
                        let commit = target
                            .lockfile
                            .resolved_commit(name)
                            .expect("checked direct Git dependency has a locked commit");
                        pinned = GitDependency {
                            git: request.git.clone(),
                            reference: GitReference::Commit(commit.to_owned()),
                        };
                        &pinned
                    } else {
                        request
                    };

                    acquire::direct_git(
                        &self.project.root,
                        self.cache_root,
                        name,
                        request,
                        self.sources,
                    )
                    .map_err(|error| failure(&path, error))?
                }
            };

            self.check_selection(name, &selection, &path)?;
            self.insert(name, selection, directory, path, None);
        }

        // A stack of pending steps keeps the DFS independent of the call stack.
        let mut steps: Vec<_> = self
            .project
            .manifest
            .dependencies
            .keys()
            .rev()
            .cloned()
            .map(Step::Visit)
            .collect();

        while let Some(step) = steps.pop() {
            match step {
                Step::Visit(name) => self.visit(name, &mut steps)?,

                Step::Require(name, request, features) => {
                    self.require(&name, &request)?;

                    if features::merge(&mut self.requested, &name, features)
                        .map_err(|error| failure(&self.path_to(&name), error))?
                    {
                        // A later consumer may enable previously unreachable dependencies.
                        if self.complete.contains(&name) {
                            // Even completed descendants can now lead back to this node.
                            self.complete.clear();
                        }
                    }

                    steps.push(Step::Visit(name));
                }

                Step::Finish(name) => {
                    let finished = self.active.pop();
                    debug_assert_eq!(finished.as_ref(), Some(&name));
                    self.complete.insert(name);
                }
            }
        }

        self.development
            .check()
            .map_err(|e| failure(&self.project.manifest.name, e))?;
        Ok(self.packages)
    }

    fn visit(&mut self, name: String, steps: &mut Vec<Step>) -> Result<(), GraphResolutionError> {
        if self.complete.contains(&name) {
            return Ok(());
        }

        let path = self.path_to(&name);

        if self.active.contains(&name) {
            return Err(failure(&path, io::Error::other("dependency cycle")));
        }

        let package = self
            .packages
            .get_mut(&name)
            .expect("visits require a selected package");

        let manifest = match &package.source {
            PackageSource::Zot { .. } => Ok(None),
            PackageSource::Git { commit, .. } => git_source::package_manifest::read_manifest(
                &package.directory,
                &name,
                commit,
                package.registry.as_ref().map(|pin| (pin, &package.plan)),
            )
            .map_err(io::Error::other),

            PackageSource::Path(_) => {
                sources::read_path_manifest(&self.project.root, &package.directory, &name)
            }
        }
        .map_err(|error| failure(&path, error))?;
        // Zot already supplied the active metadata. No extracted package exists yet.
        if !matches!(package.source, PackageSource::Zot { .. }) {
            self.requested[&name]
                .linkage
                .check(
                    manifest
                        .as_ref()
                        .map(|m| &m.build)
                        .or_else(|| self.project.manifest.adapters.get(&name)),
                )
                .map_err(|error| failure(&path, error))?;

            if package.registry.is_some() {
                let indexed = &self.indexed[&name];

                if manifest
                    .as_ref()
                    .map(|m| &m.features)
                    .unwrap_or(&features::Spec::default())
                    != &indexed.spec
                    || indexed.inactive.iter().any(|(child, expected)| {
                        let dependency = manifest.as_ref().and_then(|m| m.dependencies.get(child));
                        !matches!(dependency, Some(Dependency::Registry { version,.. })
                        if version == expected)
                    })
                {
                    return Err(failure(
                        &path,
                        io::Error::other("feature definitions differ from registry metadata"),
                    ));
                }
            }
        }

        if let Some(pin) = &package.registry {
            package.dependencies = pin.requirements.keys().cloned().collect();
            self.active.push(name.clone());
            steps.push(Step::Finish(name));
            steps.extend(package.dependencies.iter().rev().cloned().map(Step::Visit));
            return Ok(());
        }

        self.development
            .record(&name, manifest.as_ref())
            .map_err(|e| failure(&path, e))?;
        let (spec, mut dependencies) = manifest
            .map(|m| (m.features, m.dependencies))
            .unwrap_or_default();
        let (plan, inactive) = spec
            .select(self.requested[&name].clone())
            .map_err(|error| failure(&path, error))?;
        dependencies.retain(|child, _| !inactive.contains(child));
        package.plan = plan;
        package.dependencies = dependencies.keys().cloned().collect();
        self.active.push(name.clone());
        steps.push(Step::Finish(name));
        steps.extend(dependencies.into_iter().rev().map(|(child, request)| {
            let features = features::request(&package.plan.requests, &child);
            Step::Require(child, request, features)
        }));
        Ok(())
    }

    fn require(&mut self, name: &str, request: &Dependency) -> Result<(), GraphResolutionError> {
        let path = self.path_to(name);
        self.check_root_name(name, &path)?;
        let parent_name = self.active.last().expect("there is an active parent");
        let parent = &self.packages[parent_name];

        if let Some(pin) = self.packages.get(name).and_then(|p| p.registry.as_ref()) {
            return sources::check_member_edge(
                self.project,
                parent_name,
                &parent.source,
                name,
                request,
                pin,
            )
            .map_err(|error| failure(&path, error));
        }

        self.development.require(name, request);
        let selection = sources::child_selection(&self.project.root, &parent.source, name, request)
            .map_err(|error| failure(&path, error))?;

        if self.check_selection(name, &selection, &path)? {
            return Ok(());
        }

        let directory = acquire::acquire_selected(
            &self.project.root,
            self.cache_root,
            &selection,
            self.sources,
        )
        .map_err(|error| failure(&path, error))?;
        self.insert(name, selection, directory, path, None);
        Ok(())
    }

    fn check_root_name(&self, name: &str, path: &str) -> Result<(), GraphResolutionError> {
        if name == self.project.manifest.name {
            return Err(failure(
                path,
                io::Error::other("dependency uses the reserved root package name"),
            ));
        }

        Ok(())
    }

    // A package can be reused only when its source identity and selection match.
    fn check_selection(
        &self,
        name: &str,
        selection: &PackageSource,
        path: &str,
    ) -> Result<bool, GraphResolutionError> {
        if let Some(selected) = self.packages.get(name) {
            if selected.registry.is_some() {
                return Err(self.conflict("registry name conflict", name, selection, path));
            }

            if selected.source != *selection {
                let kind = if selected.source.identity() != selection.identity() {
                    "name conflict"
                } else {
                    "version conflict"
                };

                return Err(self.conflict(kind, name, selection, path));
            }

            if let Some(start) = self.active.iter().position(|active| active == name) {
                let cycle = self.active[start..].join(" -> ");
                return Err(failure(
                    path,
                    io::Error::other(format!("dependency cycle: {cycle} -> {name}")),
                ));
            }

            return Ok(true);
        }

        let (kind, location) = selection.identity();

        if let Some(other) = self.names_by_source.get(&(kind, location.to_owned())) {
            return Err(self.conflict("alias conflict", other, selection, path));
        }

        Ok(false)
    }

    fn conflict(
        &self,
        kind: &str,
        previous_name: &str,
        selection: &PackageSource,
        path: &str,
    ) -> GraphResolutionError {
        let previous = &self.packages[previous_name];
        let previous_path = &self.origins[previous_name];
        failure(
            path,
            io::Error::other(format!(
                "{kind}: {previous_path} requires {}, but {path} requires {selection}",
                previous.source
            )),
        )
    }

    fn insert(
        &mut self,
        name: &str,
        source: PackageSource,
        directory: PathBuf,
        path: String,
        registry: Option<RegistryPin>,
    ) {
        let (kind, location) = source.identity();
        self.names_by_source
            .insert((kind, location.to_owned()), name.to_owned());
        self.origins.insert(name.to_owned(), path);
        self.packages.insert(
            name.to_owned(),
            ResolvedPackage {
                plan: Default::default(),
                source,
                registry,
                directory,
                dependencies: Vec::new(),
            },
        );
    }

    fn path_to(&self, name: &str) -> String {
        format!("{} -> {name}", self.active.join(" -> "))
    }
}

fn failure(path: &str, problem: io::Error) -> GraphResolutionError {
    GraphResolutionError {
        path: path.to_owned(),
        problem,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_source::source::GitSource;
    use crate::project::manifest::{BuildKind, GitDependency, GitReference, Manifest};

    fn root_project() -> Project {
        Project {
            root: PathBuf::from("/workspace/app"),
            manifest: Manifest {
                overrides: Vec::new(),
                sources: Default::default(),
                profiles: Default::default(),
                features: Default::default(),
                name: "app".into(),
                version: semver::Version::new(1, 0, 0),
                build: BuildKind::Executable {
                    target: "app".into(),
                },
                dependencies: BTreeMap::new(),
                dev_dependencies: BTreeMap::new(),
                adapter_dependencies: BTreeMap::new(),
                adapters: BTreeMap::new(),
            },
        }
    }

    #[test]
    fn graph_rejects_a_cycle_on_the_active_path() {
        let project = root_project();
        let mut resolver =
            Resolver::new(&project, Path::new("/cache"), UpdateSources::LocalAndHttps);
        let commit = "a".repeat(40);
        resolver.insert(
            "a",
            PackageSource::Git {
                git: "../a".into(),
                commit: commit.clone(),
            },
            PathBuf::from("/cache/a"),
            "app -> a".into(),
            None,
        );
        resolver.active.extend(["a".into(), "b".into()]);
        let error = resolver
            .check_selection(
                "a",
                &PackageSource::Git {
                    git: "../a".into(),
                    commit: commit.clone(),
                },
                "app -> a -> b -> a",
            )
            .unwrap_err();
        assert!(error.to_string().contains("dependency cycle: a -> b -> a"));
        resolver.active.truncate(1);
        assert!(
            resolver
                .check_selection(
                    "a",
                    &PackageSource::Git {
                        git: "../a".into(),
                        commit: commit.clone()
                    },
                    "app -> a"
                )
                .unwrap()
        );
    }

    #[test]
    fn graph_rejects_local_children_of_https_packages_before_acquisition() {
        let project = root_project();
        let scratch = tempfile::tempdir().unwrap();
        let cache_root = scratch.path().join("cache");
        let mut resolver = Resolver::new(&project, &cache_root, UpdateSources::LocalAndHttps);
        resolver.insert(
            "remote",
            PackageSource::Git {
                git: "https://example.invalid/remote.git".into(),
                commit: "a".repeat(40),
            },
            PathBuf::from("/cache/remote"),
            "app -> remote".into(),
            None,
        );
        resolver.active.push("remote".into());

        for git in [
            "../local",
            "/etc",
            "file:///tmp/other",
            "http://example.invalid/repo",
        ] {
            let request = Dependency::Git(GitDependency {
                git: git.into(),
                reference: GitReference::Commit("b".repeat(40)),
            });
            let error = resolver.require("child", &request).unwrap_err().to_string();
            assert!(
                error.contains("app -> remote -> child") && error.contains("only require HTTPS"),
                "{error}"
            );
        }

        assert!(!cache_root.exists());
    }

    #[test]
    fn graph_normalizes_local_locations_relative_to_root() {
        let root = Path::new("/workspace/app");

        for (base, location, expected) in [
            ("/workspace/libs/a", "../b", "../libs/b"),
            ("/workspace/app", "./a:b", "./a:b"),
            ("/workspace/app", ".", "."),
            ("/workspace/app", "../../other", "../../other"),
        ] {
            let source = GitSource::parse(Path::new(base), location).unwrap();
            let normalized = source.relative_location(root).unwrap();
            assert_eq!(normalized, expected);
            let reparsed = GitSource::parse(root, &normalized).unwrap();
            assert_eq!(
                source.cache_entry(Path::new("/cache")),
                reparsed.cache_entry(Path::new("/cache"))
            );
        }
    }
}

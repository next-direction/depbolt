use std::collections::BTreeMap;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use crate::git_source::snapshot;
use crate::manifest::{Manifest, features};
use crate::project::{self, LockedSourceAccess, PackageSource};
use crate::registry::distribution;

/// A package's selected source, usable file directory and direct dependencies.
#[derive(Debug)]
#[non_exhaustive]
pub struct PreparedPackage {
    /// Agreed link mode across active consumers.
    pub linkage: crate::manifest::Linkage,
    /// Effective feature names for this package variant.
    pub features: std::collections::BTreeSet<String>,
    /// Effective CMake options for feature-configured libraries.
    pub feature_options: BTreeMap<String, bool>,
    pub source: PackageSource,
    pub directory: PathBuf,
    pub dependencies: Vec<String>,
}

/// Owns the temporary Git and Zot source trees for one build preparation.
/// Path dependencies continue to point to their original directories.
#[derive(Debug)]
pub struct PreparedSources {
    snapshot: TempDir,
    archives: Vec<TempDir>,
    packages: BTreeMap<String, PreparedPackage>,
}

impl PreparedSources {
    pub(super) fn has_zot(&self) -> bool {
        !self.archives.is_empty()
    }

    /// Returns the prepared packages. Git and Zot source paths are valid while this value is alive.
    pub fn packages(&self) -> &BTreeMap<String, PreparedPackage> {
        &self.packages
    }

    /// Add build-only edges after source resolution, before any package script runs.
    pub(super) fn apply_adapters(
        &mut self,
        manifest: &crate::manifest::Manifest,
    ) -> io::Result<()> {
        for (name, children) in &manifest.adapter_dependencies {
            if !self.packages.contains_key(name) {
                return Err(io::Error::other(format!(
                    "adapter {name:?}: package is absent from the dependency graph"
                )));
            }

            for child in children {
                if !manifest.dependencies.contains_key(child)
                    || manifest.dev_dependencies.contains_key(child)
                    || !self.packages.contains_key(child)
                {
                    return Err(io::Error::other(format!(
                        "adapters.{name}.dependencies: {child:?} must be an active direct dependency"
                    )));
                }
            }

            self.packages
                .get_mut(name)
                .expect("adapter package checked")
                .dependencies
                .extend_from_slice(children);
        }

        Ok(())
    }

    /// Returns the directory containing the temporary Git source trees.
    pub fn snapshot_directory(&self) -> &Path {
        self.snapshot.path()
    }
}

/// Prepares all locked dependencies for a build without executing their build scripts.
///
/// Zot archives must match their pinned release and pass safe extraction.
/// Git files are copied from the exact selected commits in the shared cache. Local path
/// dependencies remain live. Returns an error on an invalid lockfile, unavailable source,
/// unsupported Git tree entry or filesystem failure. Incomplete temporary trees are discarded.
pub fn prepare_locked_sources(
    start: &Path,
    cache_root: &Path,
    workspace: &Path,
    access: LockedSourceAccess,
) -> io::Result<PreparedSources> {
    let sources = project::locked_sources(start, cache_root, access).map_err(io::Error::other)?;
    prepare(sources, workspace)
}

pub(super) fn prepare(
    sources: BTreeMap<String, project::LockedSource>,
    workspace: &Path,
) -> io::Result<PreparedSources> {
    let workspace = workspace.canonicalize()?;
    let snapshot = tempfile::Builder::new()
        .prefix("sources-")
        .tempdir_in(workspace)?;
    let mut packages = BTreeMap::new();
    let mut archives = Vec::new();

    for (name, mut locked) in sources {
        let directory = match &locked.source {
            PackageSource::Git { commit, .. } => {
                let directory = snapshot.path().join(name.replace('/', "+"));
                snapshot::materialize_commit(&locked.directory, commit, &directory).map_err(
                    |error| {
                        io::Error::new(
                            error.kind(),
                            format!("dependency {name:?}, commit {commit}: {error}"),
                        )
                    },
                )?;

                directory
            }

            PackageSource::Zot { archive_digest, .. } => {
                let mut bytes = Vec::new();
                std::fs::File::open(locked.archive().expect("Zot archive path"))?
                    .take(distribution::MAX_ARCHIVE + 1)
                    .read_to_end(&mut bytes)?;
                let release = locked.release.as_ref().expect("verified Zot release");
                let tree =
                    distribution::extract(&bytes, archive_digest, release).map_err(|error| {
                        io::Error::other(format!("invalid Zot archive for {name}: {error}"))
                    })?;
                let directory = tree.path().canonicalize()?;
                let manifest = Manifest::read(&directory).map_err(io::Error::other)?;
                locked.linkage.check(Some(&manifest.build))?;
                // Defaults are already part of the effective locked selection.
                let (plan, _) = manifest.features.select(features::Request {
                    names: locked.plan.names.clone(),
                    defaults: false,
                    linkage: locked.linkage,
                })?;
                locked.plan.options = plan.options;
                archives.push(tree);
                directory
            }

            PackageSource::Path(_) => locked.directory,
        };

        packages.insert(
            name,
            PreparedPackage {
                linkage: locked.linkage,
                features: locked.plan.names,
                feature_options: locked.plan.options,
                source: locked.source,
                directory,
                dependencies: locked.dependencies,
            },
        );
    }

    Ok(PreparedSources {
        snapshot,
        packages,
        archives,
    })
}

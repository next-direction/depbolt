use std::collections::BTreeMap;

use crate::registry::RegistryPin;
use crate::sources::PackageSource;

use super::manifest::{Dependency, Manifest, features};

mod error;
mod read;
mod validate;
mod write;

pub(crate) use write::LockfileMode;

pub use error::{LockfileError, LockfileMismatch};

/// The lockfile name in the project directory.
pub const LOCKFILE_FILE_NAME: &str = "depbolt.lock";
const DIRECT_SCHEMA: i64 = 1;
const GRAPH_SCHEMA: i64 = 2;
const PATH_SCHEMA: i64 = 3;
const REGISTRY_SCHEMA: i64 = 4;
const FEATURE_SCHEMA: i64 = 5;
const OVERRIDE_SCHEMA: i64 = 6;
const ZOT_SCHEMA: i64 = 7;
const DEVELOPMENT_SCHEMA: i64 = 8;

/// A structurally valid lockfile for direct or transitive registry, Git and path dependencies.
#[derive(Debug, PartialEq, Eq)]
pub struct Lockfile {
    overrides: Vec<super::overrides::Binding>,
    requests: features::Requests,
    schema_version: i64,
    dependencies: BTreeMap<String, LockedDependency>,
    packages: BTreeMap<String, LockedPackage>,
}

#[derive(Debug, PartialEq, Eq)]
struct LockedDependency {
    request: Dependency,
    resolved_commit: Option<String>,
}

/// A selected package in a lockfile, without machine-specific cache paths.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LockedPackage {
    pub(crate) plan: features::Plan,
    pub source: PackageSource,
    /// Registry selection for an indexed release.
    pub registry: Option<RegistryPin>,
    pub dependencies: Vec<String>,
}

impl Lockfile {
    /// Returns the on-disk schema version.
    pub fn schema_version(&self) -> i64 {
        self.schema_version
    }

    /// Returns all selected packages. Schema 1 contributes its direct packages as leaves.
    pub fn packages(&self) -> &BTreeMap<String, LockedPackage> {
        &self.packages
    }

    pub(crate) fn incoming(&self) -> std::io::Result<features::Requests> {
        let mut incoming = features::Requests::new();

        for name in self.dependencies.keys() {
            incoming.insert(name.clone(), features::request(&self.requests, name));
        }

        for package in self.packages.values() {
            for name in &package.dependencies {
                features::merge(
                    &mut incoming,
                    name,
                    features::request(&package.plan.requests, name),
                )?;
            }
        }

        Ok(incoming)
    }

    /// Returns the first difference in the direct requirements, if any.
    ///
    /// Compares the stored requirements without consulting Git or checking object availability.
    pub fn check_manifest(&self, manifest: &Manifest) -> Result<(), LockfileMismatch> {
        if !self
            .overrides
            .iter()
            .map(|b| &b.rule)
            .eq(&manifest.overrides)
        {
            return Err(LockfileMismatch {
                dependency: "overrides".to_owned(),
                reason: "registry overrides differ from manifest",
            });
        }

        for (name, request) in &manifest.dependencies {
            let mismatch = |reason| LockfileMismatch {
                dependency: name.clone(),
                reason,
            };
            let locked = self
                .dependencies
                .get(name)
                .ok_or_else(|| mismatch("missing from lockfile"))?;
            if self.requests.get(name) != manifest.features.requests.get(name) {
                return Err(mismatch("feature request or linkage differs from manifest"));
            }

            match (&locked.request, request) {
                (Dependency::Git(stored), Dependency::Git(requested)) => {
                    if stored.git != requested.git {
                        return Err(mismatch("Git location differs from manifest"));
                    }
                    if !validate::same_reference(&stored.reference, &requested.reference) {
                        return Err(mismatch("Git reference differs from manifest"));
                    }
                }
                (Dependency::Registry { .. }, Dependency::Registry { .. }) => {
                    if locked.request != *request {
                        return Err(mismatch(
                            "registry or version requirement differs from manifest",
                        ));
                    }
                }
                (Dependency::Path(stored), Dependency::Path(requested)) => {
                    if stored != requested {
                        return Err(mismatch("path differs from manifest"));
                    }
                }
                _ => return Err(mismatch("source kind differs from manifest")),
            }
        }
        for name in self.dependencies.keys() {
            if !manifest.dependencies.contains_key(name) {
                return Err(LockfileMismatch {
                    dependency: name.clone(),
                    reason: "in lockfile but not in manifest",
                });
            }
        }
        if self.schema_version >= GRAPH_SCHEMA && self.packages.contains_key(&manifest.name) {
            return Err(LockfileMismatch {
                dependency: manifest.name.clone(),
                reason: "uses the reserved root package name",
            });
        }
        Ok(())
    }

    /// Looks up the stored commit ID of a direct requirement without checking availability.
    ///
    /// Call [`Self::check_manifest`] before using this ID as the project's selection.
    pub fn resolved_commit(&self, name: &str) -> Option<&str> {
        self.dependencies.get(name).and_then(|entry| {
            entry
                .resolved_commit
                .as_deref()
                .or_else(|| self.packages[name].source.commit())
        })
    }
}

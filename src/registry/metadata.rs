use std::collections::BTreeMap;
use std::path::PathBuf;

use semver::Version;
use url::Url;

use crate::resolver::VersionRequirement;

/// Origin of package metadata within a resolution.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
#[non_exhaustive]
pub enum IndexId {
    /// Canonical directory containing the package files.
    Local(PathBuf),
    /// Canonical Zot URL including its repository prefix.
    Remote(Url),
}

/// Package names are unique within an index.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct PackageId {
    pub index: IndexId,
    pub name: String,
}

/// All known releases ordered by version.
#[derive(Debug)]
#[non_exhaustive]
pub struct PackageMetadata {
    pub id: PackageId,
    pub versions: BTreeMap<Version, Release>,
}

/// Immutable source selected by an index release.
#[derive(Debug)]
#[non_exhaustive]
pub enum ReleaseSource {
    /// Git location relative to the local index or an HTTPS repository.
    Git { git: String, commit: String },
    /// Verified manifest and declared source archive digests.
    Zot {
        manifest_digest: String,
        archive_digest: String,
    },
}

/// Direct requirements and source of a single version.
#[derive(Debug)]
#[non_exhaustive]
pub struct Release {
    pub(crate) features: crate::manifest::features::Spec,
    pub(crate) inactive: BTreeMap<String, VersionRequirement>,
    pub(crate) plan: crate::manifest::features::Plan,
    pub source: ReleaseSource,
    /// Explicit registry URLs by dependency. Other children inherit the parent index.
    pub registries: BTreeMap<String, Url>,
    pub dependencies: BTreeMap<String, VersionRequirement>,
}

/// Portable origin and version constraints of an indexed release.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct RegistryPin {
    /// Relative index path or canonical Zot registry URL.
    pub index: String,
    /// Concrete release selected by the solver.
    pub version: Version,
    /// Explicit child registry URLs before applying project overrides.
    pub registries: BTreeMap<String, Url>,
    /// Active child version constraints.
    pub requirements: BTreeMap<String, VersionRequirement>,
}

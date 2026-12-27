use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use semver::Version;
use toml::Value;

use crate::resolver::VersionRequirement;
use crate::toml_fields::FieldError;

mod edit;
pub(crate) mod features;
mod parse;
pub(crate) mod targets;
#[cfg(test)]
mod tests;

pub(crate) use edit::add_with_backup;
pub use edit::{add_dependency, remove_dependency};
pub(crate) use parse::{parse_git_request, parse_path_request, parse_registry_request};

/// The manifest file name used when locating a project directory.
pub const MANIFEST_FILE_NAME: &str = "depbolt.toml";

pub(crate) fn valid_package_link(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("https://") else {
        return false;
    };

    let authority = rest.split('/').next().unwrap_or_default();

    !authority.is_empty()
        && !authority.contains('@')
        && !value.contains(['\\', '?', '#'])
        && !value.chars().any(|c| c.is_control() || c.is_whitespace())
        && url::Url::parse(value).is_ok_and(|url| url.has_host())
}

/// Validated package metadata and direct dependencies.
#[derive(Debug, PartialEq, Eq)]
pub struct Manifest {
    pub(crate) overrides: Vec<super::overrides::Rule>,
    pub name: String,
    pub version: Version,
    pub build: BuildKind,
    pub(crate) dev_dependencies: BTreeMap<String, Dependency>,
    pub dependencies: BTreeMap<String, Dependency>,
    pub(crate) sources: targets::Sources,
    pub(crate) profiles: super::profile::Profiles,
    pub(crate) features: features::Spec,
    pub(crate) adapter_dependencies: BTreeMap<String, Vec<String>>,
    pub adapters: BTreeMap<String, BuildKind>,
}

/// Link mode of a compiled package.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Linkage {
    #[default]
    Static,
    Shared,
}

impl Linkage {
    pub(crate) fn parse(value: &Value, field: &str) -> Result<Self, FieldError> {
        match value.as_str() {
            Some("static") => Ok(Self::Static),
            Some("shared") => Ok(Self::Shared),
            _ => Err(FieldError::new(field, "expected static or shared")),
        }
    }

    pub(crate) fn check(self, build: Option<&BuildKind>) -> io::Result<()> {
        let supported = match build {
            Some(BuildKind::CmakeLibrary { linkage, .. } | BuildKind::Library { linkage }) => {
                linkage.contains(&self)
            }
            _ => self == Self::Static,
        };

        if !supported {
            return Err(io::Error::other(format!(
                "package does not support {self} linkage"
            )));
        }

        Ok(())
    }
}

impl fmt::Display for Linkage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Static => "static",
            Self::Shared => "shared",
        })
    }
}

/// Build metadata for the supported C++20 package kinds.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BuildKind {
    Executable {
        target: String,
    },
    HeaderOnly {
        include_dir: String,
    },
    /// External CMake export carrying usage requirements without a library binary.
    CmakeInterface {
        cmake_package: String,
        target: String,
        cmake_options: BTreeMap<String, bool>,
    },
    /// Native library with generated CMake configuration.
    Library {
        linkage: Vec<Linkage>,
    },
    CmakeLibrary {
        linkage: Vec<Linkage>,
        cmake_package: String,
        target: String,
        cmake_options: BTreeMap<String, bool>,
    },
}

/// A Git revision, local package directory or named registry requirement.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Dependency {
    Git(GitDependency),
    Path(String),
    Registry {
        /// Project alias or the compiled default URL for implicit remote requests.
        registry: String,
        version: VersionRequirement,
    },
}

impl From<GitDependency> for Dependency {
    fn from(dependency: GitDependency) -> Self {
        Self::Git(dependency)
    }
}

/// The Git repository and revision requested for a dependency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitDependency {
    /// The repository location as written in the manifest.
    pub git: String,
    pub reference: GitReference,
}

/// A revision specified by a tag, a branch, or a full commit hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitReference {
    Tag(String),
    Branch(String),
    Commit(String),
}

impl Manifest {
    /// Reads and validates `depbolt.toml` in the given project directory.
    ///
    /// Errors include the file path and the I/O, TOML, or validation failure.
    pub fn read(project_dir: &Path) -> Result<Self, ManifestError> {
        let path = project_dir.join(MANIFEST_FILE_NAME);
        let input = fs::read_to_string(&path).map_err(|error| ManifestError {
            path: path.clone(),
            problem: ManifestProblem::Read(error),
        })?;

        Self::parse_at(&path, &input)
    }

    // A standalone library has no consumers, so only its defaults activate optional edges.
    pub(crate) fn read_root(directory: &Path) -> Result<Self, ManifestError> {
        let mut manifest = Self::read(directory)?;
        let defaults = features::Request {
            defaults: true,
            ..Default::default()
        };
        let (plan, inactive) =
            manifest
                .features
                .select(defaults)
                .map_err(|error| ManifestError {
                    path: directory.join(MANIFEST_FILE_NAME),
                    problem: invalid("features", error.to_string()),
                })?;
        manifest
            .dependencies
            .retain(|name, _| !inactive.contains(name));
        manifest.features.requests = plan.requests;
        manifest
            .dependencies
            .extend(manifest.dev_dependencies.clone());
        Ok(manifest)
    }

    pub(crate) fn parse_at(path: &Path, input: &str) -> Result<Self, ManifestError> {
        Self::parse(input).map_err(|problem| ManifestError {
            path: path.to_owned(),
            problem,
        })
    }
}

pub(crate) fn is_full_git_id(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(crate) fn valid_package_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !name.ends_with('-')
        && !name.contains("--")
}

#[derive(Debug)]
enum ManifestProblem {
    Read(io::Error),
    Syntax(toml::de::Error),
    Field(FieldError),
}

impl From<FieldError> for ManifestProblem {
    fn from(error: FieldError) -> Self {
        Self::Field(error)
    }
}

fn invalid(field: impl Into<String>, reason: impl Into<String>) -> ManifestProblem {
    FieldError::new(field, reason).into()
}

/// A manifest read or validation failure associated with its file path.
#[derive(Debug)]
pub struct ManifestError {
    path: PathBuf,
    problem: ManifestProblem,
}

impl fmt::Display for ManifestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: ", self.path.display())?;

        match &self.problem {
            ManifestProblem::Read(error) => write!(formatter, "could not read manifest: {error}"),
            ManifestProblem::Syntax(error) => write!(formatter, "{error}"),
            ManifestProblem::Field(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for ManifestError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.problem {
            ManifestProblem::Read(error) => Some(error),
            ManifestProblem::Syntax(error) => Some(error),
            ManifestProblem::Field(_) => None,
        }
    }
}

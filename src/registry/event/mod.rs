use std::collections::{BTreeMap, BTreeSet};
use std::io;

use semver::Version;
use spdx::{Expression, LicenseItem};
use url::Url;
use uuid::Uuid;

use super::QualifiedPackageName;
use crate::manifest::{self, Linkage};
use crate::resolver::{VersionRequirement, version_requirement};

#[cfg(test)]
mod tests;
mod wire;

/// One remote index entry, before applying withdrawals or detecting conflicts.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Event {
    pub name: QualifiedPackageName,
    pub version: Version,
    pub kind: Kind,
}

/// Immutable data associated with an index entry.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Kind {
    /// Metadata for a new release, with its archive described by the OCI layer.
    Release(Release),
    /// Withdraw this version from new resolutions.
    Yank { id: Uuid, reason: Option<String> },
    /// Cancel only the specified withdrawal.
    Unyank { yank_id: Uuid },
}

/// All dependency constraints in one scope.
pub type Dependencies = BTreeMap<QualifiedPackageName, Requirement>;

/// Metadata for all supported targets, independent of the reader's host.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Release {
    pub description: String,
    pub license: String,
    /// Public source repository, for display only.
    pub repository: Option<String>,
    /// Public project page, for display only.
    pub homepage: Option<String>,
    pub dependencies: Dependencies,
    pub target: BTreeMap<String, Dependencies>,
    pub features: BTreeMap<String, Feature>,
}

/// A feature may also control build options declared only in the package.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Feature {
    pub default: bool,
    pub dependencies: BTreeSet<QualifiedPackageName>,
}

/// A published dependency. A missing registry inherits the declaring registry.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Requirement {
    pub version: VersionRequirement,
    pub registry: Option<Url>,
    pub features: BTreeSet<String>,
    pub default_features: bool,
    pub optional: bool,
    pub linkage: Linkage,
}

/// Reads one v1 JSON config after the caller has verified its OCI descriptor.
/// Returns InvalidData for malformed metadata or a mismatched repository name.
/// Performs no I/O and does not authorize external registries.
pub fn read(expected: &QualifiedPackageName, bytes: &[u8]) -> io::Result<Event> {
    let config: wire::Config = serde_json::from_slice(bytes).map_err(invalid)?;
    let (schema, name, version, kind) = match config {
        wire::Config::Release {
            schema_version,
            name,
            version,
            description,
            license,
            repository,
            homepage,
            dependencies,
            target,
            features,
        } => {
            if description.trim().is_empty() || description.chars().any(char::is_control) {
                return Err(invalid("expected a nonempty single-line description"));
            }

            let expression = Expression::parse(&license)
                .map_err(|error| invalid(format!("invalid license: {error}")))?;

            for item in expression.requirements() {
                if let LicenseItem::Other(reference) = &item.req.license
                    && reference.lic_ref.is_empty()
                {
                    return Err(invalid("expected an identifier after LicenseRef-"));
                }
            }

            for link in repository.iter().chain(&homepage) {
                if !manifest::valid_package_link(link) {
                    return Err(invalid("expected a public HTTPS package link"));
                }
            }

            let release = Release {
                description,
                license,
                repository,
                homepage,
                dependencies: requirements(dependencies)?,
                target: targets(target)?,
                features: definitions(features)?,
            };
            release.validate()?;
            (schema_version, name, version, Kind::Release(release))
        }
        wire::Config::Yank {
            schema_version,
            name,
            version,
            id,
            reason,
        } => (
            schema_version,
            name,
            version,
            Kind::Yank {
                id: uuid(&id)?,
                reason,
            },
        ),
        wire::Config::Unyank {
            schema_version,
            name,
            version,
            yank_id,
        } => (
            schema_version,
            name,
            version,
            Kind::Unyank {
                yank_id: uuid(&yank_id)?,
            },
        ),
    };

    if schema != 1 {
        return Err(invalid(format!("unsupported schema-version {schema}")));
    }

    let name = name.parse::<QualifiedPackageName>().map_err(invalid)?;

    if &name != expected {
        return Err(invalid(format!("expected {expected}, found {name}")));
    }

    Ok(Event {
        name,
        version: version_requirement::release(&version).map_err(invalid)?,
        kind,
    })
}

fn invalid(message: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

fn uuid(input: &str) -> io::Result<Uuid> {
    let id = Uuid::try_parse(input).map_err(invalid)?;

    if !id.hyphenated().to_string().eq_ignore_ascii_case(input) {
        return Err(invalid("expected a hyphenated UUID"));
    }

    Ok(id)
}

fn requirements(entries: wire::Dependencies) -> io::Result<Dependencies> {
    let mut result = Dependencies::new();

    for (name, entry) in entries {
        let name = name.parse::<QualifiedPackageName>().map_err(invalid)?;
        let mut features = BTreeSet::new();

        for feature in entry.features {
            if !manifest::valid_package_name(&feature) || !features.insert(feature) {
                return Err(invalid(format!("invalid or repeated feature for {name}")));
            }
        }

        let linkage = match entry.linkage.as_deref() {
            None | Some("static") => Linkage::Static,
            Some("shared") => Linkage::Shared,
            _ => return Err(invalid(format!("invalid linkage for {name}"))),
        };
        let request = Requirement {
            version: VersionRequirement::parse(&entry.version).map_err(invalid)?,
            registry: entry
                .registry
                .as_deref()
                .map(super::registry_url)
                .transpose()
                .map_err(invalid)?,
            features,
            default_features: entry.default_features.unwrap_or(true),
            optional: entry.optional,
            linkage,
        };
        result.insert(name, request);
    }

    Ok(result)
}

fn targets(entries: BTreeMap<String, wire::Target>) -> io::Result<BTreeMap<String, Dependencies>> {
    let mut result = BTreeMap::new();

    for (target, block) in entries {
        if !matches!(target.as_str(), "linux" | "linux-x86_64" | "linux-aarch64") {
            return Err(invalid(format!("unsupported target {target:?}")));
        }

        result.insert(target, requirements(block.dependencies)?);
    }

    Ok(result)
}

fn definitions(entries: BTreeMap<String, wire::Feature>) -> io::Result<BTreeMap<String, Feature>> {
    let mut result = BTreeMap::new();

    for (name, entry) in entries {
        if !manifest::valid_package_name(&name) {
            return Err(invalid(format!("invalid feature {name:?}")));
        }

        let mut dependencies = BTreeSet::new();

        for child in entry.dependencies {
            if !dependencies.insert(child.parse().map_err(invalid)?) {
                return Err(invalid(format!("repeated dependency in feature {name}")));
            }
        }

        result.insert(
            name,
            Feature {
                default: entry.default,
                dependencies,
            },
        );
    }

    Ok(result)
}

impl Release {
    fn validate(&self) -> io::Result<()> {
        let activated: BTreeSet<_> = self
            .features
            .values()
            .flat_map(|feature| &feature.dependencies)
            .collect();

        for arch in ["linux-x86_64", "linux-aarch64"] {
            let mut active = BTreeSet::new();
            let mut optional = BTreeSet::new();

            for (name, request) in self
                .dependencies
                .iter()
                .chain(self.target.get("linux").into_iter().flatten())
                .chain(self.target.get(arch).into_iter().flatten())
            {
                if !active.insert(name) {
                    return Err(invalid(format!("duplicate dependency {name} on {arch}")));
                }

                if request.optional {
                    optional.insert(name);
                }
            }

            if let Some(name) = activated.symmetric_difference(&optional).next() {
                return Err(invalid(format!(
                    "feature references and optional dependencies disagree for {name} on {arch}"
                )));
            }
        }

        Ok(())
    }
}

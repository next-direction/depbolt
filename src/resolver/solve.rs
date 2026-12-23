use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::path::Path;
use std::{fmt, io};

use pubgrub::{
    DefaultStringReporter, Dependencies, DependencyProvider, PackageResolutionStatistics,
    PubGrubError, Ranges, Reporter,
};
use semver::Version;

use super::VersionRequirement;
use crate::manifest::features::{self, Requests};
use crate::project::overrides;
use crate::registry::index::PackageIndex;
use crate::registry::{
    self, LocalIndex, MetadataProvider, PackageId, PackageMetadata, QualifiedPackageName, Release,
};

/// Failure to read metadata or to select compatible releases.
#[derive(Debug)]
#[non_exhaustive]
pub enum ResolutionError {
    /// The index could not supply valid metadata.
    Metadata(io::Error),
    /// Explanation of incompatible requirements.
    Conflict(String),
}

impl fmt::Display for ResolutionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Metadata(error) => write!(formatter, "package metadata error: {error}"),
            Self::Conflict(report) => write!(formatter, "version conflict: {report}"),
        }
    }
}

impl std::error::Error for ResolutionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Metadata(error) => Some(error),
            Self::Conflict(_) => None,
        }
    }
}

/// Selects one release per reachable package from a single index.
/// Reads metadata on demand without fetching sources or writing a lockfile.
///
/// # Errors
///
/// Returns a metadata error if an index lookup fails or a conflict if no solution exists.
pub fn resolve_versions(
    index: &dyn MetadataProvider,
    requirements: &BTreeMap<String, VersionRequirement>,
) -> Result<BTreeMap<PackageId, Version>, ResolutionError> {
    Ok(resolve_releases(
        Sources::Single(index),
        requirements,
        &Requests::new(),
        Preferences::default(),
    )?
    .into_iter()
    .map(|(id, (version, _))| (id, version))
    .collect())
}

#[derive(Default)]
pub(crate) struct Preferences<'a> {
    pub additional: BTreeMap<String, Vec<VersionRequirement>>,
    pub target: Option<&'a str>,
    pub locked: BTreeMap<&'a str, &'a crate::registry::RegistryPin>,
}

pub(crate) type RemoteLoader<'a> =
    dyn Fn(&str, &QualifiedPackageName) -> io::Result<PackageIndex> + 'a;

pub(crate) enum Sources<'a> {
    Single(&'a dyn MetadataProvider),
    Routed {
        root: &'a Path,
        direct: &'a BTreeMap<String, String>,
        bindings: &'a [overrides::Binding],
        registries: &'a BTreeMap<String, String>,
        remote: &'a RemoteLoader<'a>,
    },
}

impl Sources<'_> {
    fn key(&self, parent: Option<(&Key, &Release)>, name: &str) -> Key {
        let index = match self {
            Self::Single(_) => None,
            Self::Routed {
                direct, bindings, ..
            } => {
                let source = parent
                    .and_then(|(key, release)| {
                        release
                            .registries
                            .get(name)
                            .map(|url| url.as_str())
                            .or(key.index.as_deref())
                    })
                    .unwrap_or_else(|| &direct[name]);
                Some(overrides::effective(bindings, name, source).to_owned())
            }
        };

        Key {
            name: name.to_owned(),
            index,
        }
    }

    fn load(&self, key: &Key) -> io::Result<PackageMetadata> {
        match self {
            Self::Single(index) => index.package(&key.name),
            Self::Routed {
                root,
                registries,
                remote,
                ..
            } => {
                let location = key.index.as_ref().expect("routed key has an index");

                if !key.name.contains('/') {
                    return LocalIndex::open(&root.join(location))?.package(&key.name);
                }

                if location != registry::DEFAULT_REGISTRY
                    && !registries.values().any(|url| url == location)
                {
                    return Err(io::Error::other(format!(
                        "unconfigured registry {location} for {}",
                        key.name
                    )));
                }

                let url = registry::registry_url(location)?;
                let name = key.name.parse()?;
                let index = remote(location, &name).map_err(|error| {
                    io::Error::new(error.kind(), format!("{location}/{name}: {error}"))
                })?;

                if index.name() != &name {
                    return Err(io::Error::other(format!(
                        "expected registry package {name}"
                    )));
                }

                registry::remote::metadata(url, index)
            }
        }
    }
}

pub(crate) fn resolve_releases(
    index: Sources<'_>,
    requirements: &BTreeMap<String, VersionRequirement>,
    requests: &Requests,
    preferences: Preferences<'_>,
) -> Result<BTreeMap<PackageId, (Version, Release)>, ResolutionError> {
    let provider = Provider {
        index,
        requirements,
        requests,
        preferences,
        packages: RefCell::default(),
    };

    let selected = match pubgrub::resolve(&provider, Package::Root, Version::new(0, 0, 0)) {
        Ok(selected) => selected,
        Err(PubGrubError::NoSolution(tree)) => {
            let report =
                shared_conflict(&provider.index, requirements, &provider.packages.borrow())
                    .unwrap_or_else(|| {
                        DefaultStringReporter::report(&tree)
                            .replace("the project 0.0.0", "the project")
                            .replace(
                                "the project is forbidden",
                                "the project dependencies cannot be resolved",
                            )
                    });
            return Err(ResolutionError::Conflict(report));
        }
        Err(
            PubGrubError::ErrorRetrievingDependencies { source, .. }
            | PubGrubError::ErrorChoosingVersion { source, .. }
            | PubGrubError::ErrorInShouldCancel(source),
        ) => {
            return Err(ResolutionError::Metadata(source));
        }
    };

    let mut packages = provider.packages.into_inner();
    let mut result = BTreeMap::new();

    let mut active = BTreeMap::<Key, features::Request>::new();

    for package in selected.keys() {
        if let Package::Feature(name, Some(feature)) = package {
            active
                .entry(name.clone())
                .or_default()
                .names
                .insert(feature.clone());
        }
    }

    for (package, version) in selected {
        if let Package::Indexed(name) = package {
            let mut package = packages
                .remove(&name)
                .expect("solver selected a known package");
            let mut release = package
                .versions
                .remove(&version)
                .expect("solver selected a known release");
            let (plan, inactive) = release
                .features
                .select(active.remove(&name).unwrap_or_default())
                .map_err(ResolutionError::Metadata)?;
            release.plan = plan;
            for child in inactive {
                if let Some(version) = release.dependencies.remove(&child) {
                    release.inactive.insert(child, version);
                }
            }

            result.insert(package.id, (version, release));
        }
    }

    Ok(result)
}

// A failed branch alone cannot explain why every possible selection failed.
// Only summarize requirements that hold for every choice of direct releases.
fn shared_conflict(
    index: &Sources<'_>,
    requirements: &BTreeMap<String, VersionRequirement>,
    packages: &BTreeMap<Key, PackageMetadata>,
) -> Option<String> {
    let mut consumers = BTreeMap::new();

    for (name, request) in requirements {
        let parent = index.key(None, name);
        let mut candidates = packages
            .get(&parent)?
            .versions
            .iter()
            .filter(|(version, _)| request.matches(version));
        let Some((version, release)) = candidates.next() else {
            continue;
        };

        if candidates.next().is_some() {
            continue;
        }

        for (child, requirement) in &release.dependencies {
            if release.features.optional.contains(child) {
                continue;
            }

            consumers
                .entry(index.key(Some((&parent, release)), child))
                .or_insert_with(Vec::new)
                .push((name, version, requirement));
        }
    }

    for (child, requests) in consumers {
        let Some(metadata) = packages.get(&child) else {
            continue;
        };

        if requests.len() < 2
            || metadata
                .versions
                .keys()
                .any(|version| requests.iter().all(|(_, _, req)| req.matches(version)))
        {
            continue;
        }

        let mut report = format!("{child}\n\n");

        for (name, version, requirement) in requests {
            report.push_str(&format!("  {name} {version} requires {requirement}\n"));
        }

        report.push_str("\nNo available version satisfies all requirements.");
        return Some(report);
    }

    None
}

// Features and options must follow the same effective origin as their package.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
struct Key {
    name: String,
    index: Option<String>,
}

impl fmt::Display for Key {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.name)
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum Package {
    Root,
    Indexed(Key),
    // Feature nodes share the exact release of their real package. None requests defaults.
    Feature(Key, Option<String>),
    Option(Key, String),
    // A single selection shared by every incoming edge, even across different indexes.
    Origin(String),
    Linkage(Key),
}

impl fmt::Display for Package {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Root => formatter.write_str("the project"),
            Self::Indexed(name) => name.fmt(formatter),
            Self::Feature(name, Some(feature)) => write!(formatter, "{name} feature {feature}"),
            Self::Feature(name, None) => write!(formatter, "{name} default features"),
            Self::Origin(name) => write!(formatter, "{name} registry"),
            Self::Linkage(name) => write!(formatter, "{name} linkage (0.0.0=static, 1.0.0=shared)"),
            Self::Option(name, key) => {
                write!(formatter, "{name} option {key} (0.0.0=false, 1.0.0=true)")
            }
        }
    }
}

struct Provider<'a> {
    requests: &'a Requests,
    preferences: Preferences<'a>,
    index: Sources<'a>,
    requirements: &'a BTreeMap<String, VersionRequirement>,
    packages: RefCell<BTreeMap<Key, PackageMetadata>>,
}

impl DependencyProvider for Provider<'_> {
    type P = Package;
    type V = Version;
    type VS = Ranges<Version>;
    type Priority = (bool, Reverse<Package>);
    type M = String;
    type Err = io::Error;

    fn prioritize(
        &self,
        package: &Package,
        _: &Self::VS,
        _: &PackageResolutionStatistics,
    ) -> Self::Priority {
        let is_target = matches!(package, Package::Indexed(name)
            if self.preferences.target == Some(name.name.as_str()));
        (is_target, Reverse(package.clone()))
    }

    fn choose_version(&self, package: &Package, range: &Self::VS) -> io::Result<Option<Version>> {
        let name = match package {
            Package::Root => {
                let root = Version::new(0, 0, 0);
                return Ok(range.contains(&root).then_some(root));
            }
            Package::Origin(_) => {
                let Sources::Routed { registries, .. } = &self.index else {
                    unreachable!("only routed packages have registry constraints")
                };

                return Ok((0..=registries.len())
                    .map(|index| Version::new(index as u64, 0, 0))
                    .find(|version| range.contains(version)));
            }
            Package::Option(..) | Package::Linkage(_) => {
                return Ok([Version::new(0, 0, 0), Version::new(1, 0, 0)]
                    .into_iter()
                    .find(|v| range.contains(v)));
            }
            Package::Indexed(name) | Package::Feature(name, _) => name,
        };

        let packages = self.packages.borrow();
        let versions = &packages[name].versions;

        if let Some(pin) = self.preferences.locked.get(name.name.as_str())
            && name.index.as_ref() == Some(&pin.index)
            && range.contains(&pin.version)
            && versions.contains_key(&pin.version)
        {
            return Ok(Some(pin.version.clone()));
        }

        Ok(versions.keys().rev().find(|v| range.contains(*v)).cloned())
    }

    fn get_dependencies(
        &self,
        package: &Package,
        version: &Version,
    ) -> io::Result<Dependencies<Package, Self::VS, String>> {
        let mut packages = self.packages.borrow_mut();
        let mut dependencies = pubgrub::DependencyConstraints::default();
        let mut loaded = Vec::new();
        let (requirements, requests, include) = match package {
            Package::Root => (self.requirements, self.requests, Edges::All),
            Package::Option(..) | Package::Origin(_) | Package::Linkage(_) => {
                return Ok(Dependencies::Available(dependencies));
            }

            Package::Indexed(name) | Package::Feature(name, _) => {
                let release = &packages[name].versions[version];
                let spec = &release.features;
                let (edges, options) = match package {
                    Package::Indexed(_) => (Edges::Required(&spec.optional), &spec.fixed),
                    Package::Feature(_, feature) => {
                        dependencies.insert(
                            Package::Indexed(name.clone()),
                            Ranges::singleton(version.clone()),
                        );

                        let Some(feature) = feature else {
                            for (key, definition) in &spec.definitions {
                                if definition.default {
                                    dependencies.insert(
                                        Package::Feature(name.clone(), Some(key.clone())),
                                        Ranges::singleton(version.clone()),
                                    );
                                }
                            }

                            return Ok(Dependencies::Available(dependencies));
                        };

                        let Some(definition) = spec.definitions.get(feature) else {
                            return Ok(Dependencies::Unavailable(format!(
                                "unknown feature {feature}"
                            )));
                        };

                        (
                            Edges::Enabled(&definition.dependencies),
                            &definition.options,
                        )
                    }
                    _ => unreachable!("only release nodes have options"),
                };

                for (key, value) in options {
                    dependencies.insert(
                        Package::Option(name.clone(), key.clone()),
                        Ranges::singleton(Version::new(u64::from(*value), 0, 0)),
                    );
                }

                (&release.dependencies, &spec.requests, edges)
            }
        };

        for (name, requirement) in requirements {
            if !include.contains(name) {
                continue;
            }

            let parent = match package {
                Package::Indexed(key) | Package::Feature(key, _) => {
                    Some((key, &packages[key].versions[version]))
                }
                _ => None,
            };
            let key = self.index.key(parent, name);
            let metadata = match packages.get(&key) {
                Some(metadata) => metadata,
                None => {
                    let metadata = self.index.load(&key)?;
                    loaded.push((key.clone(), metadata));
                    &loaded.last().expect("just loaded package").1
                }
            };
            let mut range = requirement.range(metadata.versions.keys());

            if matches!(package, Package::Root)
                && let Some(additional) = self.preferences.additional.get(name)
            {
                for other in additional {
                    range = range.intersection(&other.range(metadata.versions.keys()));
                }
            }

            let request = features::request(requests, name);

            if let Sources::Routed { registries, .. } = &self.index
                && name.contains('/')
            {
                // Use the first alias of a canonical URL. Zero denotes the compiled default.
                let origin = std::iter::once(registry::DEFAULT_REGISTRY)
                    .chain(registries.values().map(String::as_str))
                    .position(|url| Some(url) == key.index.as_deref())
                    .expect("registry was authorized when loading metadata");
                dependencies.insert(
                    Package::Origin(name.clone()),
                    Ranges::singleton(Version::new(origin as u64, 0, 0)),
                );
                let shared = request.linkage == crate::manifest::Linkage::Shared;
                dependencies.insert(
                    Package::Linkage(key.clone()),
                    Ranges::singleton(Version::new(u64::from(shared), 0, 0)),
                );
            }

            if request.defaults
                && metadata
                    .versions
                    .values()
                    .any(|r| r.features.definitions.values().any(|f| f.default))
            {
                dependencies.insert(Package::Feature(key.clone(), None), range.clone());
            }

            for feature in request.names {
                dependencies.insert(Package::Feature(key.clone(), Some(feature)), range.clone());
            }

            dependencies.insert(Package::Indexed(key.clone()), range);
        }

        packages.extend(loaded);
        Ok(Dependencies::Available(dependencies))
    }
}

enum Edges<'a> {
    All,
    Required(&'a features::Names),
    Enabled(&'a features::Names),
}

impl Edges<'_> {
    fn contains(&self, name: &str) -> bool {
        match self {
            Self::All => true,
            Self::Required(optional) => !optional.contains(name),
            Self::Enabled(enabled) => enabled.contains(name),
        }
    }
}

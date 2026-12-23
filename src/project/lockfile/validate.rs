use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::git_source::source::GitSource;
use crate::project::manifest::{Dependency, GitReference};
use crate::project::overrides;
use crate::sources::{self, PackageSource};
use crate::toml_fields::FieldError;

use super::{LockedDependency, LockedPackage};

fn normalized_location(root: &Path, git: &str, field: &str) -> Result<String, FieldError> {
    let source =
        GitSource::parse(root, git).map_err(|error| FieldError::new(field, error.to_string()))?;
    source
        .relative_location(root)
        .map_err(|error| FieldError::new(field, error.to_string()))
}

pub(super) fn validate_graph(
    root: &Path,
    direct: &BTreeMap<String, LockedDependency>,
    packages: &BTreeMap<String, LockedPackage>,
    bindings: &[overrides::Binding],
) -> Result<(), FieldError> {
    let mut sources = BTreeMap::new();
    for (name, package) in packages {
        if let Some(pin) = &package.registry
            && !matches!(package.source, PackageSource::Zot { .. })
        {
            let field = format!("packages.{name}.index");
            let index = sources::path_directory(root, &pin.index)
                .and_then(|path| sources::relative_path(root, &path))
                .map_err(|error| FieldError::new(&field, error.to_string()))?;

            if index != pin.index || index.chars().any(char::is_control) || index.trim().is_empty()
            {
                return Err(FieldError::new(
                    field,
                    "expected a normalized relative index path",
                ));
            }
        }

        let (key, normalized, is_https) = match &package.source {
            PackageSource::Zot { .. } => {
                let index = &package.registry.as_ref().expect("parsed Zot pin").index;
                (
                    format!("packages.{name}.index"),
                    format!("{index}/{name}"),
                    false,
                )
            }
            PackageSource::Git { git, .. } => {
                let field = format!("packages.{name}.git");
                let normalized = normalized_location(root, git, &field)?;
                let https = matches!(GitSource::parse(root, git), Ok(GitSource::Https(_)));
                (field, normalized, https)
            }
            PackageSource::Path(path) => {
                let field = format!("packages.{name}.path");
                let directory = sources::path_directory(root, path)
                    .map_err(|error| FieldError::new(&field, error.to_string()))?;
                if directory == root {
                    return Err(FieldError::new(
                        field,
                        "a path dependency cannot select the project root",
                    ));
                }
                let normalized = sources::relative_path(root, &directory)
                    .map_err(|error| FieldError::new(&field, error.to_string()))?;
                (field, normalized, false)
            }
        };
        if normalized != package.source.location() {
            return Err(FieldError::new(
                &key,
                "expected a normalized project-relative source location",
            ));
        }
        if let Some(previous) = sources.insert(package.source.identity(), name) {
            return Err(FieldError::new(
                &key,
                format!("alias conflict with package {previous:?}"),
            ));
        }
        for child in &package.dependencies {
            let field = format!("packages.{name}.dependencies");
            let child_package = packages
                .get(child)
                .ok_or_else(|| FieldError::new(&field, format!("missing package {child:?}")))?;
            match (&package.registry, &child_package.registry) {
                (Some(parent), Some(selected))
                    if overrides::effective(
                        bindings,
                        child,
                        parent
                            .registries
                            .get(child)
                            .map_or(&parent.index, |url| url.as_str()),
                    ) == selected.index =>
                {
                    if !parent.requirements[child].matches(&selected.version) {
                        return Err(FieldError::new(
                            field,
                            format!("version of {child:?} does not match registry requirement"),
                        ));
                    }
                }
                (None, None) => {}
                (None, Some(_))
                    if name.contains('/')
                        && matches!(package.source, PackageSource::Path(_))
                        && matches!(child_package.source, PackageSource::Zot { .. }) => {}
                _ => {
                    return Err(FieldError::new(
                        field,
                        format!("registry mismatch for {child:?}"),
                    ));
                }
            }

            if is_https
                && !matches!(&child_package.source,
                PackageSource::Git { git, .. } if matches!(GitSource::parse(root, git), Ok(GitSource::Https(_))))
            {
                return Err(FieldError::new(
                    field,
                    "an HTTPS package may only require HTTPS sources",
                ));
            }
            if matches!(package.source, PackageSource::Git { .. })
                && matches!(child_package.source, PackageSource::Path(_))
            {
                return Err(FieldError::new(
                    field,
                    "a Git package may not require a path dependency",
                ));
            }
        }
    }
    for (name, dependency) in direct {
        let package = packages
            .get(name)
            .ok_or_else(|| FieldError::new(format!("packages.{name}"), "missing direct package"))?;
        if let Some(pin) = &package.registry {
            let Dependency::Registry { version, .. } = &dependency.request else {
                return Err(FieldError::new(
                    format!("packages.{name}"),
                    "unexpected registry package",
                ));
            };

            if !version.matches(&pin.version) {
                return Err(FieldError::new(
                    format!("packages.{name}.version"),
                    "does not match direct registry requirement",
                ));
            }

            continue;
        }

        match (&dependency.request, &package.source) {
            (Dependency::Registry { registry, .. }, _)
                if name.contains('/') && registry == crate::registry::DEFAULT_REGISTRY => {}
            (Dependency::Git(request), PackageSource::Git { git, commit }) => {
                let normalized =
                    normalized_location(root, &request.git, &format!("dependencies.{name}.git"))?;
                if normalized != *git {
                    return Err(FieldError::new(
                        format!("packages.{name}.git"),
                        "does not match the direct source",
                    ));
                }
                if Some(commit.as_str()) != dependency.resolved_commit.as_deref() {
                    return Err(FieldError::new(
                        format!("packages.{name}.resolved-commit"),
                        "does not match the direct commit",
                    ));
                }
            }
            (Dependency::Path(request), PackageSource::Path(path)) => {
                let field = format!("dependencies.{name}.path");
                let normalized = sources::path_directory(root, request)
                    .and_then(|directory| sources::relative_path(root, &directory))
                    .map_err(|error| FieldError::new(&field, error.to_string()))?;
                if normalized != *path {
                    return Err(FieldError::new(
                        format!("packages.{name}.path"),
                        "does not match the direct source",
                    ));
                }
            }
            _ => {
                return Err(FieldError::new(
                    format!("packages.{name}"),
                    "source kind does not match the direct dependency",
                ));
            }
        }
    }
    validate_reachability(direct, packages)
}

fn validate_reachability(
    direct: &BTreeMap<String, LockedDependency>,
    packages: &BTreeMap<String, LockedPackage>,
) -> Result<(), FieldError> {
    let mut complete = BTreeSet::new();
    let mut active = Vec::new();
    // Enter and exit each node explicitly to support deep graphs without recursive calls.
    let mut pending: Vec<_> = direct
        .keys()
        .rev()
        .map(|name| (name.as_str(), false))
        .collect();
    while let Some((name, exiting)) = pending.pop() {
        if exiting {
            active.pop();
            complete.insert(name);
            continue;
        }
        if complete.contains(name) {
            continue;
        }
        if let Some(start) = active.iter().position(|active| *active == name) {
            let cycle = active[start..].join(" -> ");
            return Err(FieldError::new(
                format!("packages.{name}.dependencies"),
                format!("dependency cycle: {cycle} -> {name}"),
            ));
        }
        active.push(name);
        pending.push((name, true));
        pending.extend(
            packages[name]
                .dependencies
                .iter()
                .rev()
                .map(|child| (child.as_str(), false)),
        );
    }
    if let Some(name) = packages
        .keys()
        .find(|name| !complete.contains(name.as_str()))
    {
        return Err(FieldError::new(
            format!("packages.{name}"),
            "package is unreachable from direct dependencies",
        ));
    }
    Ok(())
}

pub(super) fn same_reference(stored: &GitReference, requested: &GitReference) -> bool {
    match (stored, requested) {
        (GitReference::Commit(stored), GitReference::Commit(requested)) => {
            stored.eq_ignore_ascii_case(requested)
        }
        _ => stored == requested,
    }
}

impl super::Lockfile {
    /// Checks configured registry origins without reading any package index files.
    pub(crate) fn check_registries(&self, root: &Path) -> Result<(), super::LockfileError> {
        if self.schema_version != super::DEVELOPMENT_SCHEMA
            && self.overrides.is_empty()
            && !self
                .dependencies
                .values()
                .any(|d| matches!(d.request, Dependency::Registry { .. }))
        {
            return Ok(());
        }

        let path = root.join(".depbolt/config.toml");
        let failure = |problem| super::LockfileError {
            path: path.clone(),
            problem: super::error::LockfileProblem::Read(problem),
        };
        let settings = crate::project::config::read_config(&path).map_err(failure)?;
        let config = &settings.registries;
        let root = root.canonicalize().map_err(failure)?;

        let bindings = overrides::bind(&root, config, self.overrides.iter().map(|b| &b.rule))
            .map_err(failure)?;

        if bindings != self.overrides {
            return Err(failure(std::io::Error::other(
                "registry override paths differ from depbolt.lock, run update",
            )));
        }

        for (name, package) in &self.packages {
            let explicit =
                settings.local.contains_key(name) && !settings.members.contains_key(name);
            let sibling = self.dependencies.get(name).is_some_and(|direct| {
                matches!(&direct.request, Dependency::Registry { registry, .. }
                    if settings.uses_member(name, registry, &bindings))
            });

            if name.contains('/') && (package.registry.is_none() || explicit || sibling) {
                let expected = settings
                    .local
                    .get(name)
                    .map(|d| sources::development_source(&root, d))
                    .transpose()
                    .map_err(failure)?;

                if expected.as_ref() != Some(&package.source)
                    || bindings.iter().any(|b| b.rule.name == *name)
                {
                    return Err(failure(std::io::Error::other(format!(
                        "local override differs from depbolt.lock for {name}, run update"
                    ))));
                }
            }

            if let Some(pin) = &package.registry
                && matches!(package.source, PackageSource::Zot { .. })
                && pin.index != crate::registry::DEFAULT_REGISTRY
                && !config.values().any(|url| url == &pin.index)
            {
                return Err(failure(std::io::Error::other(format!(
                    "unconfigured registry for {name}"
                ))));
            }
        }

        for (name, direct) in &self.dependencies {
            let Dependency::Registry { registry, .. } = &direct.request else {
                continue;
            };

            let source = overrides::location(&root, config, registry, name).map_err(failure)?;
            let index = overrides::effective(&bindings, name, &source);
            let Some(pin) = &self.packages[name].registry else {
                continue;
            };

            if pin.index != index {
                return Err(failure(std::io::Error::other(format!(
                    "registry {registry:?} differs from depbolt.lock for {name:?}, run update"
                ))));
            }
        }

        Ok(())
    }
}

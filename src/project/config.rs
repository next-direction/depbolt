use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use semver::Version;
use toml::{Table, Value};

use crate::registry::{self, PackageId, Release};
use crate::resolver::{self, ResolutionError};
use crate::toml_fields::{self, FieldError};

use super::manifest::{self, Dependency, features};
use super::{Project, overrides};

impl Project {
    /// Selects registry releases for this project's direct registry requirements and
    /// their transitive index dependencies. Git and path requests are handled separately.
    /// Reads local indexes and fetches and caches anonymous Zot metadata over HTTPS.
    /// Never fetches sources or writes a lockfile.
    ///
    /// # Errors
    ///
    /// Returns an error for missing or invalid configuration, index failures or conflicts.
    pub fn resolve_registry_versions(
        &self,
    ) -> Result<BTreeMap<PackageId, Version>, ResolutionError> {
        Ok(self
            .resolve_registry_releases(None, &registry::remote::loader(None))?
            .into_iter()
            .map(|(id, (version, _))| (id, version))
            .collect())
    }

    pub(crate) fn resolve_registry_releases(
        &self,
        target: Option<resolver::TargetedUpdate<'_>>,
        remote: &resolver::solve::RemoteLoader<'_>,
    ) -> Result<BTreeMap<PackageId, (Version, Release)>, ResolutionError> {
        let mut requests = BTreeMap::new();
        let mut direct = BTreeMap::new();

        if self.manifest.overrides.is_empty()
            && !self
                .manifest
                .dependencies
                .values()
                .any(|d| matches!(d, Dependency::Registry { .. }))
        {
            return Ok(BTreeMap::new());
        }

        let config = self.root.join(".depbolt/config.toml");
        let settings = read_config(&config).map_err(ResolutionError::Metadata)?;
        let registries = &settings.registries;
        let bindings = overrides::bind(&self.root, registries, self.manifest.overrides.iter())
            .map_err(ResolutionError::Metadata)?;
        let mut preferences = resolver::solve::Preferences::default();
        let mut selected = features::Requests::new();
        let edges = super::workspace::registry_edges(self, &settings, &bindings)
            .map_err(ResolutionError::Metadata)?;

        for edge in edges {
            let name = edge.name;
            let location = overrides::location(&self.root, registries, &edge.registry, &name)
                .map_err(|error| {
                    ResolutionError::Metadata(io::Error::other(format!(
                        "{}: {error}",
                        config.display()
                    )))
                })?;
            let origin = overrides::effective(&bindings, &name, &location);

            if let Some(previous) = direct.insert(name.clone(), location.clone())
                && overrides::effective(&bindings, &name, &previous) != origin
            {
                return Err(ResolutionError::Conflict(format!(
                    "conflicting registries for {name}"
                )));
            }

            features::merge(&mut selected, &name, edge.features)
                .map_err(ResolutionError::Metadata)?;

            if let Some(previous) = requests.insert(name.clone(), edge.version) {
                preferences
                    .additional
                    .entry(name)
                    .or_default()
                    .push(previous);
            }
        }

        if let Some(target) = target {
            for (name, package) in target.lockfile.packages() {
                if let Some(pin) = &package.registry {
                    if name == target.name {
                        preferences.target = Some(name);
                    } else {
                        preferences.locked.insert(name, pin);
                    }
                }
            }
        }

        resolver::solve::resolve_releases(
            resolver::solve::Sources::Routed {
                root: &self.root,
                direct: &direct,
                bindings: &bindings,
                registries,
                remote: &|url, name| {
                    let mut index = remote(url, name)?;
                    settings.security.filter(url, &mut index);
                    Ok(index)
                },
            },
            &requests,
            &selected,
            preferences,
        )
    }
}

#[derive(Default)]
pub(crate) struct Settings {
    pub security: registry::age::Security,
    pub registries: BTreeMap<String, String>,
    pub local: BTreeMap<String, Dependency>,
    pub members: BTreeMap<String, String>,
}

pub(crate) fn read_config(path: &Path) -> io::Result<Settings> {
    let mut settings = read_file(path)?;
    let project = path
        .parent()
        .and_then(Path::parent)
        .expect("project config path");
    settings.members = super::workspace::siblings(project)?;
    settings
        .members
        .retain(|name, _| !settings.local.contains_key(name));

    for (name, path) in &settings.members {
        settings
            .local
            .insert(name.clone(), Dependency::Path(path.clone()));
    }

    Ok(settings)
}

fn read_file(path: &Path) -> io::Result<Settings> {
    let directory = path
        .parent()
        .expect("project config has a parent directory");
    let at_path =
        |error: io::Error| io::Error::new(error.kind(), format!("{}: {error}", path.display()));

    let metadata = |file: &Path| match file.symlink_metadata() {
        Ok(meta) => Ok(Some(meta)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(at_path(error)),
    };

    let Some(parent) = metadata(directory)? else {
        return Ok(Settings::default());
    };

    if !parent.is_dir() {
        return Err(at_path(io::Error::other("expected a regular directory")));
    }

    let Some(file) = metadata(path)? else {
        return Ok(Settings::default());
    };

    if !file.is_file() {
        return Err(at_path(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a regular config file in a regular directory",
        )));
    }

    let input = fs::read_to_string(path).map_err(at_path)?;
    let table = input
        .parse::<Table>()
        .map_err(|error| at_path(io::Error::new(io::ErrorKind::InvalidData, error)))?;
    parse_config(&table).map_err(|error| {
        at_path(io::Error::new(
            io::ErrorKind::InvalidData,
            error.to_string(),
        ))
    })
}

fn parse_config(table: &Table) -> Result<Settings, FieldError> {
    toml_fields::check_keys(table, "", &["registries", "overrides", "security"])?;
    let mut settings = Settings::default();

    if let Some(value) = table.get("security") {
        let security = value
            .as_table()
            .ok_or_else(|| FieldError::new("security", "expected a table"))?;

        if let Some(entries) = security.get("exceptions")
            && !entries
                .as_array()
                .is_some_and(|items| items.iter().all(Value::is_table))
        {
            return Err(FieldError::new(
                "security.exceptions",
                "expected an array of tables",
            ));
        }

        settings.security = value
            .clone()
            .try_into()
            .map_err(|e: toml::de::Error| FieldError::new("security", e.to_string()))?;
        settings
            .security
            .validate()
            .map_err(|e| FieldError::new("security", e.to_string()))?;

        if !table.contains_key("registries") && !table.contains_key("overrides") {
            return Ok(settings);
        }
    }

    if let Some(value) = table.get("overrides") {
        let entries = value
            .as_table()
            .ok_or_else(|| FieldError::new("overrides", "expected a table"))?;

        for (name, value) in entries {
            let field = format!("overrides.{name}");
            name.parse::<registry::QualifiedPackageName>()
                .map_err(|e| FieldError::new(&field, e.to_string()))?;
            let entry = value
                .as_table()
                .ok_or_else(|| FieldError::new(&field, "expected a table"))?;
            let prefix = format!("{field}.");
            let source = if entry.contains_key("path") {
                toml_fields::check_keys(entry, &prefix, &["path"])?;
                Dependency::Path(manifest::parse_path_request(&field, entry)?)
            } else {
                toml_fields::check_keys(entry, &prefix, &["git", "commit"])?;
                Dependency::Git(manifest::parse_git_request(&field, entry)?)
            };

            settings.local.insert(name.clone(), source);
        }

        if !table.contains_key("registries") {
            return Ok(settings);
        }
    }

    let registries = toml_fields::required(table, "", "registries", "a table", Value::as_table)?;

    for (name, entry) in registries {
        let field = format!("registries.{name}");

        if !manifest::valid_package_name(name) {
            return Err(FieldError::new(field, "expected a valid registry name"));
        }

        let entry = entry
            .as_table()
            .ok_or_else(|| FieldError::new(&field, "expected a table"))?;
        let prefix = format!("{field}.");
        let location = if entry.contains_key("url") {
            toml_fields::check_keys(entry, &prefix, &["url"])?;
            let url = toml_fields::required(entry, &prefix, "url", "a string", Value::as_str)?;
            registry::registry_url(url)
                .map_err(|error| FieldError::new(format!("{prefix}url"), error.to_string()))?;
            url.to_owned()
        } else {
            toml_fields::check_keys(entry, &prefix, &["path"])?;
            manifest::parse_path_request(&field, entry)?
        };

        settings.registries.insert(name.clone(), location);
    }

    Ok(settings)
}

#[cfg(test)]
mod tests;

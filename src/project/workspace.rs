use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::Path;

use toml::{Table, Value};

use super::manifest::{Dependency, MANIFEST_FILE_NAME, Manifest, features};
use super::profile::{self, Profile, Profiles};
use super::{Project, config::Settings, overrides};
use crate::registry::DEFAULT_REGISTRY;
use crate::resolver::VersionRequirement;
use crate::sources;
use crate::toml_fields::{self, FieldError};

pub(crate) const FILE: &str = "depbolt-workspace.toml";

pub(crate) fn read(root: &Path) -> Result<Table, FieldError> {
    let input = fs::read_to_string(root.join(FILE))
        .map_err(|error| FieldError::new(FILE, error.to_string()))?;
    let table = input
        .parse::<Table>()
        .map_err(|error| FieldError::new(FILE, error.to_string()))?;
    toml_fields::check_keys(&table, "", &["members", "profile", "prefer-local"])?;

    if table.get("prefer-local").is_some_and(|v| !v.is_bool()) {
        return Err(FieldError::new("prefer-local", "expected a boolean"));
    }

    Ok(table)
}

pub(crate) fn enclosing(project: &Path) -> io::Result<Option<(&Path, Table)>> {
    for root in project.ancestors().skip(1) {
        let path = root.join(FILE);

        match path.symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
            Ok(metadata) if !metadata.is_file() => {
                return Err(io::Error::other(format!(
                    "{}: expected a regular file",
                    path.display()
                )));
            }
            Ok(_) => {}
        }

        let invalid = |error: FieldError| io::Error::other(format!("{}: {error}", path.display()));
        let table = read(root).map_err(invalid)?;
        let entries = toml_fields::required(&table, "", "members", "an array", Value::as_array)
            .map_err(invalid)?;
        let relative = project.strip_prefix(root).expect("ancestor is a prefix");

        if entries
            .iter()
            .filter_map(Value::as_str)
            .any(|entry| entry == relative.as_os_str())
        {
            return Ok(Some((root, table)));
        }

        break;
    }

    Ok(None)
}

pub(crate) fn profiles_for(project: &Path) -> io::Result<Profiles> {
    let Some((root, table)) = enclosing(project)? else {
        return Ok(Profiles::new());
    };
    profile::parse(&table)
        .map_err(|error| io::Error::other(format!("{}: {error}", root.join(FILE).display())))
}

fn prefer_local(table: &Table) -> bool {
    table
        .get("prefer-local")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

pub(crate) fn siblings(project: &Path) -> io::Result<BTreeMap<String, String>> {
    let mut paths = BTreeMap::new();

    if let Some((root, table)) = enclosing(project)?
        && prefer_local(&table)
    {
        let members = read_members(root, None)
            .map_err(|error| io::Error::other(format!("{FILE}: {error}")))?;

        for (member, name) in members {
            let path = root.join(member);

            if path != project && name.contains('/') {
                paths.insert(name, sources::relative_path(project, &path)?);
            }
        }
    }

    Ok(paths)
}

pub(crate) fn read_members(
    root: &Path,
    selected: Option<&str>,
) -> Result<Vec<(String, String)>, FieldError> {
    let invalid = |error: io::Error| FieldError::new(FILE, error.to_string());

    match root.join(MANIFEST_FILE_NAME).symlink_metadata() {
        Ok(_) => {
            return Err(FieldError::new(
                MANIFEST_FILE_NAME,
                "workspace root must not be a project",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(invalid(error)),
    }

    let table = read(root)?;
    profile::parse(&table)?;
    let entries = toml_fields::required(&table, "", "members", "an array", Value::as_array)?;

    if entries.is_empty() {
        return Err(FieldError::new("members", "expected at least one project"));
    }

    let mut names = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut members = Vec::new();

    for (index, entry) in entries.iter().enumerate() {
        let field = format!("members[{index}]");
        let member = entry.as_str().ok_or_else(|| {
            FieldError::new(&field, format!("expected a path string, got {entry:?}"))
        })?;
        let field = format!("{field} ({member:?})");

        if !seen.insert(member) {
            return Err(FieldError::new(field, "duplicate member"));
        }

        check_path(root, member).map_err(|error| FieldError::new(&field, error.to_string()))?;
        let directory = root.join(member);
        let manifest = Manifest::read(&directory)
            .map_err(|error| FieldError::new(&field, error.to_string()))?;

        if let Some(name) = selected {
            Profile::resolve(&directory, &manifest.profiles, name)
                .map_err(|error| FieldError::new(&field, error.to_string()))?;
        }

        if prefer_local(&table)
            && manifest.name.contains('/')
            && !names.insert(manifest.name.clone())
        {
            return Err(FieldError::new(
                field,
                format!("duplicate workspace package {}", manifest.name),
            ));
        }

        members.push((member.to_owned(), manifest.name));
    }

    Ok(members)
}

pub(crate) fn check_path(root: &Path, member: &str) -> io::Result<()> {
    let mut directory = root.to_owned();

    for part in member.split('/') {
        if matches!(part, "" | "." | "..") || part.chars().any(char::is_control) {
            return Err(io::Error::other(
                "expected a relative path below the workspace root",
            ));
        }

        directory.push(part);

        if !directory.symlink_metadata()?.is_dir() {
            return Err(io::Error::other("expected a directory without symlinks"));
        }
    }

    if !directory
        .join(MANIFEST_FILE_NAME)
        .symlink_metadata()
        .map_err(|error| io::Error::other(format!("{MANIFEST_FILE_NAME}: {error}")))?
        .is_file()
    {
        return Err(io::Error::other("expected a regular depbolt.toml"));
    }

    Ok(())
}

pub(super) struct Edge {
    pub name: String,
    pub registry: String,
    pub version: VersionRequirement,
    pub features: features::Request,
}

impl Settings {
    pub(crate) fn uses_member(
        &self,
        name: &str,
        registry: &str,
        bindings: &[overrides::Binding],
    ) -> bool {
        registry == DEFAULT_REGISTRY
            && self.members.contains_key(name)
            && !bindings.iter().any(|b| b.rule.name == name)
    }
}

// Discover registry constraints behind local members before running PubGrub.
// Revisit a member when another consumer enables additional features.
pub(super) fn registry_edges(
    project: &Project,
    settings: &Settings,
    bindings: &[overrides::Binding],
) -> io::Result<Vec<Edge>> {
    let mut edges = Vec::new();
    let mut requested = features::Requests::new();
    let mut pending = Vec::new();
    let mut next = Some(&project.manifest);

    loop {
        let member;
        let (dependencies, active, inactive) = if let Some(root) = next.take() {
            (
                &root.dependencies,
                root.features.requests.clone(),
                features::Names::new(),
            )
        } else if let Some(name) = pending.pop() {
            let path = sources::path_directory(&project.root, &settings.members[&name])?;
            member = Manifest::read(&path).map_err(io::Error::other)?;
            let (plan, inactive) = member.features.select(requested[&name].clone())?;
            (&member.dependencies, plan.requests, inactive)
        } else {
            break;
        };

        for (name, dep) in dependencies {
            let Dependency::Registry { registry, version } = dep else {
                continue;
            };

            if inactive.contains(name) {
                continue;
            }

            if name == &project.manifest.name {
                return Err(io::Error::other(format!(
                    "dependency uses the reserved root package name {name}"
                )));
            }

            let request = features::request(&active, name);

            if settings.uses_member(name, registry, bindings) {
                if features::merge(&mut requested, name, request)? {
                    pending.push(name.clone());
                }
            } else if settings.local.contains_key(name) && !settings.members.contains_key(name) {
                if registry != DEFAULT_REGISTRY || bindings.iter().any(|b| b.rule.name == *name) {
                    return Err(io::Error::other(format!(
                        "conflicting source overrides for {name}"
                    )));
                }
            } else {
                edges.push(Edge {
                    name: name.clone(),
                    registry: registry.clone(),
                    version: version.clone(),
                    features: request,
                });
            }
        }
    }

    Ok(edges)
}

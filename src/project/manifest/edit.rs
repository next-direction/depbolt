use std::env;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;

use toml_edit::{DocumentMut, InlineTable, Item, Table, Value};

use crate::project::{self, ProjectError};
use crate::registry::QualifiedPackageName;

use super::{Dependency, GitReference, MANIFEST_FILE_NAME, Manifest};

/// Adds a direct dependency to the project containing the current directory.
///
/// Returns an error if the name is already present or the resulting manifest is invalid.
pub fn add_dependency(name: &OsStr, dependency: impl Into<Dependency>) -> Result<(), ProjectError> {
    add_with_backup(name, dependency.into()).map(|_| ())
}

pub(crate) struct ManifestEdit {
    root: std::path::PathBuf,
    input: String,
    updated: String,
    permissions: fs::Permissions,
}

impl ManifestEdit {
    pub(crate) fn rollback(self) -> Result<(), ProjectError> {
        let path = self.root.join(MANIFEST_FILE_NAME);
        let lock = File::open(&self.root).map_err(|error| update_error(&path, error))?;
        lock.lock().map_err(|error| update_error(&path, error))?;

        if !path.symlink_metadata().is_ok_and(|m| m.is_file())
            || fs::read_to_string(&path).map_err(|error| update_error(&path, error))?
                != self.updated
        {
            return Err(ProjectError::Edit {
                path,
                reason: "manifest changed during resolution, skipping rollback".into(),
            });
        }

        replace_manifest(&self.root, &path, &self.input, self.permissions)
    }
}

pub(crate) fn add_with_backup(
    name: &OsStr,
    dependency: Dependency,
) -> Result<ManifestEdit, ProjectError> {
    let name = if matches!(dependency, Dependency::Registry { .. }) {
        name.to_str()
            .filter(|n| n.parse::<QualifiedPackageName>().is_ok())
            .ok_or_else(|| ProjectError::InvalidName(name.to_owned()))?
    } else {
        project::package_name(name)?
    };
    edit_manifest(|path, document| {
        let dependencies = document
            .entry("dependencies")
            .or_insert(Item::Table(Table::new()))
            .as_table_like_mut()
            .ok_or_else(|| ProjectError::Edit {
                path: path.to_owned(),
                reason: "dependencies must be a table".to_owned(),
            })?;
        if dependencies.contains_key(name) {
            return Err(ProjectError::DependencyExists {
                path: path.to_owned(),
                name: name.to_owned(),
            });
        }
        dependencies.insert(name, Item::Value(dependency_entry(dependency)));
        Ok(())
    })
}

/// Removes a direct dependency from the project containing the current directory.
///
/// Returns an error if the name is absent from the manifest.
pub fn remove_dependency(name: &OsStr) -> Result<(), ProjectError> {
    let name = name
        .to_str()
        .filter(|value| {
            super::valid_package_name(value) || value.parse::<QualifiedPackageName>().is_ok()
        })
        .ok_or_else(|| ProjectError::InvalidName(name.to_owned()))?;

    edit_manifest(|path, document| {
        document
            .get_mut("dependencies")
            .and_then(Item::as_table_like_mut)
            .and_then(|dependencies| dependencies.remove(name))
            .map(|_| ())
            .ok_or_else(|| ProjectError::DependencyNotFound {
                path: path.to_owned(),
                name: name.to_owned(),
            })
    })
    .map(|_| ())
}

fn edit_manifest(
    edit: impl FnOnce(&Path, &mut DocumentMut) -> Result<(), ProjectError>,
) -> Result<ManifestEdit, ProjectError> {
    let start = env::current_dir().map_err(ProjectError::CurrentDirectory)?;
    let project = project::find_project(&start)?;
    let path = project.root.join(MANIFEST_FILE_NAME);

    // The directory stays the same when the manifest is replaced.
    let lock = File::open(&project.root)
        .map_err(|source| project::inspect_error(&project.root, source))?;
    lock.lock().map_err(|source| update_error(&path, source))?;

    let metadata =
        fs::symlink_metadata(&path).map_err(|source| project::inspect_error(&path, source))?;
    if !metadata.is_file() {
        return Err(ProjectError::Conflict {
            path,
            expected: "a regular manifest file",
        });
    }

    let input =
        fs::read_to_string(&path).map_err(|source| project::inspect_error(&path, source))?;
    Manifest::parse_at(&path, &input).map_err(ProjectError::Manifest)?;
    let mut document = input
        .parse::<DocumentMut>()
        .map_err(|error| ProjectError::Edit {
            path: path.clone(),
            reason: error.to_string(),
        })?;
    edit(&path, &mut document)?;

    let updated = document.to_string();
    Manifest::parse_at(&path, &updated).map_err(ProjectError::Manifest)?;
    replace_manifest(&project.root, &path, &updated, metadata.permissions())?;
    Ok(ManifestEdit {
        root: project.root,
        input,
        updated,
        permissions: metadata.permissions(),
    })
}

fn dependency_entry(dependency: Dependency) -> Value {
    let mut entry = InlineTable::new();
    match dependency {
        Dependency::Git(dependency) => {
            entry.insert("git", Value::from(dependency.git));
            let (key, reference) = match dependency.reference {
                GitReference::Tag(reference) => ("tag", reference),
                GitReference::Branch(reference) => ("branch", reference),
                GitReference::Commit(reference) => ("commit", reference),
            };
            entry.insert(key, Value::from(reference));
        }
        Dependency::Registry { registry, version } => {
            if registry == crate::registry::DEFAULT_REGISTRY {
                return Value::from(version.to_string());
            }

            entry.insert("version", Value::from(version.to_string()));
            entry.insert("registry", Value::from(registry));
        }
        Dependency::Path(path) => {
            entry.insert("path", Value::from(path));
        }
    }
    entry.fmt();
    Value::InlineTable(entry)
}

fn replace_manifest(
    root: &Path,
    path: &Path,
    input: &str,
    permissions: fs::Permissions,
) -> Result<(), ProjectError> {
    let write = || -> io::Result<()> {
        let mut temporary = tempfile::NamedTempFile::new_in(root)?;
        temporary.write_all(input.as_bytes())?;
        temporary.as_file().set_permissions(permissions)?;
        temporary.as_file().sync_all()?;
        temporary.persist(path).map_err(|error| error.error)?;
        Ok(())
    };
    write().map_err(|source| update_error(path, source))
}

fn update_error(path: &Path, source: io::Error) -> ProjectError {
    ProjectError::Update {
        path: path.to_owned(),
        source,
    }
}

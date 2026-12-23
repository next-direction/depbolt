use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use semver::Version;
use toml::{Table, Value};

use crate::git_source::source::GitSource;
use crate::project::manifest;
use crate::resolver::{VersionRequirement, version_requirement};
use crate::toml_fields::{self, FieldError};

use super::{IndexId, MetadataProvider, PackageId, PackageMetadata, Release, ReleaseSource};

/// A directory with one TOML file per package.
#[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct LocalIndex {
    root: PathBuf,
}

impl LocalIndex {
    /// Resolves the index directory, failing if it is missing, inaccessible or not a directory.
    pub fn open(root: &Path) -> io::Result<Self> {
        let root = root.canonicalize().map_err(|error| at_path(root, error))?;

        if !root
            .metadata()
            .map_err(|error| at_path(&root, error))?
            .is_dir()
        {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                root.display().to_string(),
            ));
        }

        Ok(Self { root })
    }
}

impl MetadataProvider for LocalIndex {
    fn package(&self, name: &str) -> io::Result<PackageMetadata> {
        if !manifest::valid_package_name(name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid package name {name:?}"),
            ));
        }

        let path = self.root.join(format!("{name}.toml"));
        let metadata = path
            .symlink_metadata()
            .map_err(|error| at_path(&path, error))?;

        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: expected a regular file", path.display()),
            ));
        }

        let input = fs::read_to_string(&path).map_err(|error| at_path(&path, error))?;
        let versions = parse_package(&self.root, name, &input).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: {error}", path.display()),
            )
        })?;

        Ok(PackageMetadata {
            id: PackageId {
                index: IndexId::Local(self.root.clone()),
                name: name.to_owned(),
            },
            versions,
        })
    }
}

fn at_path(path: &Path, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{}: {error}", path.display()))
}

fn parse_package(
    root: &Path,
    name: &str,
    input: &str,
) -> Result<BTreeMap<Version, Release>, FieldError> {
    let table = input
        .parse::<Table>()
        .map_err(|error| FieldError::new("TOML", error.to_string()))?;
    toml_fields::check_keys(&table, "", &["schema-version", "name", "versions"])?;

    if toml_fields::required(
        &table,
        "",
        "schema-version",
        "an integer",
        Value::as_integer,
    )? != 1
    {
        return Err(FieldError::new("schema-version", "expected 1"));
    }

    if toml_fields::required(&table, "", "name", "a string", Value::as_str)? != name {
        return Err(FieldError::new("name", format!("expected {name:?}")));
    }

    let entries = toml_fields::required(&table, "", "versions", "an array", Value::as_array)?;

    if entries.is_empty() {
        return Err(FieldError::new("versions", "expected at least one release"));
    }

    let mut versions = BTreeMap::new();

    for (index, entry) in entries.iter().enumerate() {
        let field = format!("versions[{index}]");
        let table = entry
            .as_table()
            .ok_or_else(|| FieldError::new(&field, "expected a table"))?;
        let prefix = format!("{field}.");
        toml_fields::check_keys(
            table,
            &prefix,
            &[
                "version",
                "git",
                "commit",
                "dependencies",
                "features",
                "target",
                "cmake-options",
            ],
        )?;
        let value = toml_fields::required(table, &prefix, "version", "a string", Value::as_str)?;
        let version = version_requirement::release(value)
            .map_err(|reason| FieldError::new(format!("{prefix}version"), reason))?;
        let release = manifest::targets::select(table.clone(), &prefix, None, |variant, _| {
            parse_release(root, variant, &prefix)
        })?;

        if versions.insert(version, release).is_some() {
            return Err(FieldError::new(
                format!("{prefix}version"),
                format!("duplicate release {value}"),
            ));
        }
    }

    Ok(versions)
}

fn parse_release(root: &Path, mut entry: Table, prefix: &str) -> Result<Release, FieldError> {
    let features = manifest::features::Spec::parse(&mut entry, prefix, None)?;
    let table = &entry;
    let git = toml_fields::required(table, prefix, "git", "a string", Value::as_str)?;

    if git.trim().is_empty() || git.chars().any(char::is_control) {
        return Err(FieldError::new(
            format!("{prefix}git"),
            "expected a Git location without control characters",
        ));
    }

    GitSource::parse(root, git)
        .map_err(|error| FieldError::new(format!("{prefix}git"), error.to_string()))?;
    let commit = toml_fields::required(table, prefix, "commit", "a string", Value::as_str)?;

    if !manifest::is_full_git_id(commit) {
        return Err(FieldError::new(
            format!("{prefix}commit"),
            "expected a full Git commit ID",
        ));
    }

    let mut dependencies = BTreeMap::new();

    if let Some(value) = table.get("dependencies") {
        let field = format!("{prefix}dependencies");
        let requests = value
            .as_table()
            .ok_or_else(|| FieldError::new(&field, "expected a table"))?;

        for (name, request) in requests {
            let key = format!("{field}.{name}");

            if !manifest::valid_package_name(name) {
                return Err(FieldError::new(key, "invalid package name"));
            }

            let text = if let Some(fields) = request.as_table() {
                let path = format!("{key}.");
                toml_fields::check_keys(fields, &path, &["version"])?;
                toml_fields::required(fields, &path, "version", "a string", Value::as_str)?
            } else {
                request
                    .as_str()
                    .ok_or_else(|| FieldError::new(&key, "expected a string or table"))?
            };
            let requirement = VersionRequirement::parse(text)
                .map_err(|error| FieldError::new(key, error.to_string()))?;
            dependencies.insert(name.clone(), requirement);
        }
    }

    Ok(Release {
        features,
        inactive: BTreeMap::new(),
        plan: Default::default(),
        source: ReleaseSource::Git {
            git: git.to_owned(),
            commit: commit.to_owned(),
        },
        registries: BTreeMap::new(),
        dependencies,
    })
}

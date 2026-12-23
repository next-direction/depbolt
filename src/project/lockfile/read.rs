use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use toml::{Table, Value};

use crate::manifest::features;
use crate::project::manifest::{self, Dependency, GitReference};
use crate::registry::{self, QualifiedPackageName, RegistryPin};
use crate::resolver::{VersionRequirement, version_requirement};
use crate::sources::PackageSource;
use crate::toml_fields::{self, FieldError};

use super::error::LockfileProblem;
use super::{
    DIRECT_SCHEMA, GRAPH_SCHEMA, LOCKFILE_FILE_NAME, LockedDependency, LockedPackage, Lockfile,
    LockfileError, PATH_SCHEMA, REGISTRY_SCHEMA, validate,
};

impl Lockfile {
    /// Reads `depbolt.lock` without contacting Git. `Ok(None)` means the file is absent.
    ///
    /// Returns an error with the path for an unreadable or invalid lockfile, including a
    /// directory or a symbolic link at that path. Use [`Self::check_manifest`] separately
    /// to detect an otherwise valid lockfile that no longer matches the manifest.
    pub fn read(project_dir: &Path) -> Result<Option<Self>, LockfileError> {
        let path = project_dir.join(LOCKFILE_FILE_NAME);
        read_lockfile(&path).map_err(|problem| LockfileError { path, problem })
    }
}

pub(super) fn read_lockfile(path: &Path) -> Result<Option<Lockfile>, LockfileProblem> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err(LockfileProblem::NotRegularFile),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(LockfileProblem::Read(error)),
    }
    let input = fs::read_to_string(path).map_err(LockfileProblem::Read)?;
    parse_lockfile(&input, path.parent().expect("lockfile path has a parent")).map(Some)
}

pub(super) fn parse_lockfile(input: &str, project_dir: &Path) -> Result<Lockfile, LockfileProblem> {
    let table: Table = input.parse().map_err(LockfileProblem::Syntax)?;
    parse_fields(&table, project_dir)
}

fn parse_fields(table: &Table, project_dir: &Path) -> Result<Lockfile, LockfileProblem> {
    let version =
        toml_fields::required(table, "", "schema-version", "an integer", Value::as_integer)?;
    let keys: &[&str] = match version {
        super::OVERRIDE_SCHEMA | super::ZOT_SCHEMA | super::DEVELOPMENT_SCHEMA => &[
            "schema-version",
            "dependencies",
            "packages",
            "requests",
            "overrides",
        ],
        super::FEATURE_SCHEMA => &["schema-version", "dependencies", "packages", "requests"],
        DIRECT_SCHEMA => &["schema-version", "dependencies"],
        GRAPH_SCHEMA | PATH_SCHEMA | REGISTRY_SCHEMA => {
            &["schema-version", "dependencies", "packages"]
        }
        _ => return Err(FieldError::new(
            "schema-version",
            format!(
                "unsupported lockfile version {version}; only versions 1 through 8 are supported"
            ),
        )
        .into()),
    };
    toml_fields::check_keys(table, "", keys)?;
    let dependencies =
        toml_fields::required(table, "", "dependencies", "a table", Value::as_table)?;
    let dependencies = dependencies
        .iter()
        .map(|(name, value)| Ok((name.clone(), parse_dependency(name, value, version)?)))
        .collect::<Result<BTreeMap<_, _>, FieldError>>()?;
    let overrides = if version == super::OVERRIDE_SCHEMA || table.contains_key("overrides") {
        let root = fs::canonicalize(project_dir).map_err(LockfileProblem::Read)?;
        crate::project::overrides::parse_locked(table, &root, version >= super::ZOT_SCHEMA)?
    } else {
        Vec::new()
    };

    let packages = if version == DIRECT_SCHEMA {
        dependencies
            .iter()
            .map(|(name, dependency)| {
                let Dependency::Git(request) = &dependency.request else {
                    unreachable!("schema 1 only accepts Git dependencies");
                };
                (
                    name.clone(),
                    LockedPackage {
                        plan: Default::default(),
                        source: PackageSource::Git {
                            git: request.git.clone(),
                            commit: dependency
                                .resolved_commit
                                .clone()
                                .expect("Git dependencies have a commit"),
                        },
                        registry: None,
                        dependencies: Vec::new(),
                    },
                )
            })
            .collect()
    } else {
        let packages = toml_fields::required(table, "", "packages", "a table", Value::as_table)?;
        let packages = packages
            .iter()
            .map(|(name, value)| Ok((name.clone(), parse_package(name, value, version)?)))
            .collect::<Result<BTreeMap<_, _>, FieldError>>()?;
        let root = fs::canonicalize(project_dir).map_err(LockfileProblem::Read)?;
        validate::validate_graph(&root, &dependencies, &packages, &overrides)?;
        packages
    };
    let mut root = Table::new();

    if let Some(requests) = table.get("requests") {
        root.insert("requests".into(), requests.clone());
    }

    let requests = features::read_plan(&mut root, "")?.requests;

    if requests
        .keys()
        .any(|child| !dependencies.contains_key(child))
    {
        return Err(FieldError::new("requests", "expected direct dependency").into());
    }

    for (name, package) in &packages {
        if package
            .plan
            .requests
            .keys()
            .any(|child| !package.dependencies.contains(child))
        {
            return Err(FieldError::new(
                format!("packages.{name}.requests"),
                "expected active dependency",
            )
            .into());
        }
    }

    Ok(Lockfile {
        overrides,
        requests,
        schema_version: version,
        dependencies,
        packages,
    })
}

fn parse_dependency(
    name: &str,
    value: &Value,
    schema: i64,
) -> Result<LockedDependency, FieldError> {
    let field = format!("dependencies.{name}");
    let remote = schema >= super::ZOT_SCHEMA && name.parse::<QualifiedPackageName>().is_ok();

    if !remote && !manifest::valid_package_name(name) {
        return Err(FieldError::new(field, "expected a valid package name"));
    }
    let entry = value
        .as_table()
        .ok_or_else(|| FieldError::new(&field, "expected a table"))?;
    let prefix = format!("{field}.");
    if remote && !entry.contains_key("registry") {
        toml_fields::check_keys(entry, &prefix, &["version"])?;
        let text = toml_fields::required(entry, &prefix, "version", "a string", Value::as_str)?;
        let version = VersionRequirement::parse(text)
            .map_err(|error| FieldError::new(&field, error.to_string()))?;
        return Ok(LockedDependency {
            request: Dependency::Registry {
                registry: registry::DEFAULT_REGISTRY.to_owned(),
                version,
            },
            resolved_commit: None,
        });
    }

    if schema >= REGISTRY_SCHEMA && entry.contains_key("registry") {
        return Ok(LockedDependency {
            request: manifest::parse_registry_request(&field, entry)?,
            resolved_commit: None,
        });
    }

    if entry.contains_key("path") && schema >= PATH_SCHEMA {
        toml_fields::check_keys(entry, &prefix, &["path"])?;
        return Ok(LockedDependency {
            request: Dependency::Path(manifest::parse_path_request(&field, entry)?),
            resolved_commit: None,
        });
    }
    toml_fields::check_keys(
        entry,
        &prefix,
        &["git", "tag", "branch", "commit", "resolved-commit"],
    )?;
    let request = manifest::parse_git_request(&field, entry)?;
    if Path::new(&request.git).is_absolute()
        || request
            .git
            .split_once("://")
            .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("file"))
    {
        return Err(FieldError::new(
            format!("{prefix}git"),
            "local Git sources in a lockfile must use a relative path, not an absolute path or file:// URL",
        ));
    }
    let resolved =
        toml_fields::required(entry, &prefix, "resolved-commit", "a string", Value::as_str)?;
    if !manifest::is_full_git_id(resolved) {
        return Err(FieldError::new(
            format!("{prefix}resolved-commit"),
            "expected a full Git commit hash (40 or 64 hexadecimal characters)",
        ));
    }
    if let GitReference::Commit(requested) = &request.reference
        && !requested.eq_ignore_ascii_case(resolved)
    {
        return Err(FieldError::new(
            format!("{prefix}resolved-commit"),
            "does not match the requested commit",
        ));
    }
    Ok(LockedDependency {
        request: Dependency::Git(request),
        resolved_commit: Some(resolved.to_ascii_lowercase()),
    })
}

fn parse_package(name: &str, value: &Value, schema: i64) -> Result<LockedPackage, FieldError> {
    let field = format!("packages.{name}");
    let remote = schema >= super::ZOT_SCHEMA && name.parse::<QualifiedPackageName>().is_ok();

    if !remote && !manifest::valid_package_name(name) {
        return Err(FieldError::new(field, "expected a valid package name"));
    }
    let entry = value
        .as_table()
        .ok_or_else(|| FieldError::new(&field, "expected a table"))?;
    let prefix = format!("{field}.");
    let mut fields;
    let (entry, plan) = if schema >= super::FEATURE_SCHEMA {
        fields = entry.clone();
        let plan = features::read_plan(&mut fields, &prefix)?;
        (&fields, plan)
    } else {
        (entry, features::Plan::default())
    };
    let source = if remote && (schema == super::ZOT_SCHEMA || entry.contains_key("index")) {
        toml_fields::check_keys(
            entry,
            &prefix,
            &[
                "index",
                "version",
                "manifest-digest",
                "archive-digest",
                "dependencies",
                "registries",
            ],
        )?;

        if value.get("cmake-options").is_some() {
            return Err(FieldError::new(&field, "unexpected Zot CMake options"));
        }

        let digest = |key| {
            let text = toml_fields::required(entry, &prefix, key, "a string", Value::as_str)?;
            registry::check_digest(text)
                .map_err(|error| FieldError::new(format!("{prefix}{key}"), error.to_string()))?;
            Ok::<_, FieldError>(text.to_owned())
        };
        let index = toml_fields::required(entry, &prefix, "index", "a string", Value::as_str)?;
        registry::registry_url(index)
            .map_err(|error| FieldError::new(format!("{prefix}index"), error.to_string()))?;

        PackageSource::Zot {
            repository: format!("{index}/{name}"),
            manifest_digest: digest("manifest-digest")?,
            archive_digest: digest("archive-digest")?,
        }
    } else if entry.contains_key("path") && schema >= PATH_SCHEMA {
        toml_fields::check_keys(entry, &prefix, &["path", "dependencies"])?;
        PackageSource::Path(manifest::parse_path_request(&field, entry)?)
    } else {
        let allowed: &[&str] = if schema >= REGISTRY_SCHEMA && entry.contains_key("index") {
            &["index", "version", "git", "resolved-commit", "dependencies"]
        } else {
            &["git", "resolved-commit", "dependencies"]
        };
        toml_fields::check_keys(entry, &prefix, allowed)?;
        let git = toml_fields::required(entry, &prefix, "git", "a string", Value::as_str)?;
        if git.trim().is_empty() || git.chars().any(char::is_control) {
            return Err(FieldError::new(
                format!("{prefix}git"),
                "expected a non-empty Git location without control characters",
            ));
        }
        let commit =
            toml_fields::required(entry, &prefix, "resolved-commit", "a string", Value::as_str)?;
        if !manifest::is_full_git_id(commit) {
            return Err(FieldError::new(
                format!("{prefix}resolved-commit"),
                "expected a full Git commit hash (40 or 64 hexadecimal characters)",
            ));
        }
        PackageSource::Git {
            git: git.to_owned(),
            commit: commit.to_ascii_lowercase(),
        }
    };
    if entry.contains_key("index") {
        let pin = parse_pin(entry, &prefix, remote)?;
        return Ok(LockedPackage {
            plan,
            source,
            dependencies: pin.requirements.keys().cloned().collect(),
            registry: Some(pin),
        });
    }

    let values =
        toml_fields::required(entry, &prefix, "dependencies", "an array", Value::as_array)?;
    let mut dependencies = Vec::new();
    for value in values {
        let name = value
            .as_str()
            .filter(|name| {
                manifest::valid_package_name(name)
                    || (schema == super::DEVELOPMENT_SCHEMA
                        && name.parse::<QualifiedPackageName>().is_ok())
            })
            .ok_or_else(|| {
                FieldError::new(
                    format!("{prefix}dependencies"),
                    "expected valid package names",
                )
            })?;
        if dependencies
            .last()
            .is_some_and(|previous: &String| previous.as_str() >= name)
        {
            return Err(FieldError::new(
                format!("{prefix}dependencies"),
                "package names must be unique and sorted",
            ));
        }
        dependencies.push(name.to_owned());
    }
    Ok(LockedPackage {
        plan,
        registry: None,
        source,
        dependencies,
    })
}

fn parse_pin(entry: &Table, prefix: &str, remote: bool) -> Result<RegistryPin, FieldError> {
    let index = toml_fields::required(entry, prefix, "index", "a string", Value::as_str)?;
    let version = toml_fields::required(entry, prefix, "version", "a string", Value::as_str)?;
    let version = version_requirement::release(version)
        .map_err(|reason| FieldError::new(format!("{prefix}version"), reason))?;
    let dependencies =
        toml_fields::required(entry, prefix, "dependencies", "a table", Value::as_table)?;
    let mut requirements = BTreeMap::new();

    for (name, value) in dependencies {
        let field = format!("{prefix}dependencies.{name}");

        if (remote && name.parse::<QualifiedPackageName>().is_err())
            || (!remote && !manifest::valid_package_name(name))
        {
            return Err(FieldError::new(field, "invalid package name"));
        }

        let text = value
            .as_str()
            .ok_or_else(|| FieldError::new(&field, "expected a string"))?;
        let requirement = VersionRequirement::parse(text)
            .map_err(|error| FieldError::new(field, error.to_string()))?;
        requirements.insert(name.clone(), requirement);
    }

    let mut registries = BTreeMap::new();

    if entry.contains_key("registries") {
        let edges = toml_fields::required(entry, prefix, "registries", "a table", Value::as_table)?;

        for (child, value) in edges {
            let field = format!("{prefix}registries.{child}");
            let url = value
                .as_str()
                .filter(|_| requirements.contains_key(child))
                .ok_or_else(|| {
                    FieldError::new(&field, "expected registry URL for an active dependency")
                })?;
            registries.insert(
                child.clone(),
                registry::registry_url(url)
                    .map_err(|error| FieldError::new(field, error.to_string()))?,
            );
        }
    }

    Ok(RegistryPin {
        registries,
        index: index.to_owned(),
        version,
        requirements,
    })
}

use std::collections::BTreeMap;
use std::path::Path;

use semver::Version;
use toml::{Table, Value};

use crate::resolver::VersionRequirement;
use crate::toml_fields::{self, FieldError};

use super::{
    BuildKind, Dependency, GitDependency, GitReference, Manifest, ManifestProblem, invalid,
    is_full_git_id, valid_package_name,
};

impl Manifest {
    pub(super) fn parse(input: &str) -> Result<Self, ManifestProblem> {
        let table: Table = input.parse().map_err(ManifestProblem::Syntax)?;

        if toml_fields::required(
            &table,
            "",
            "schema-version",
            "an integer",
            Value::as_integer,
        )? != 1
        {
            return Err(invalid("schema-version", "only version 1 is supported"));
        }

        toml_fields::check_keys(
            &table,
            "",
            &[
                "schema-version",
                "package",
                "distribution",
                "build",
                "dependencies",
                "dev-dependencies",
                "adapters",
                "features",
                "profile",
                "overrides",
                "target",
            ],
        )?;

        let package = toml_fields::required(&table, "", "package", "a table", Value::as_table)?;
        toml_fields::check_keys(
            package,
            "package.",
            &[
                "name",
                "version",
                "description",
                "license",
                "repository",
                "homepage",
            ],
        )?;

        for key in ["repository", "homepage"] {
            if let Some(value) = package.get(key)
                && !value.as_str().is_some_and(super::valid_package_link)
            {
                return Err(invalid(
                    format!("package.{key}"),
                    "expected a public HTTPS link without credentials, query or fragment",
                ));
            }
        }

        for key in ["description", "license"] {
            if let Some(value) = package.get(key) {
                let text = value
                    .as_str()
                    .filter(|v| !v.trim().is_empty() && !v.contains(['\n', '\r']))
                    .ok_or_else(|| {
                        invalid(format!("package.{key}"), "expected a nonempty single line")
                    })?;

                if key == "license" {
                    spdx::Expression::parse(text)
                        .map_err(|e| invalid("package.license", e.to_string()))?;
                }
            }
        }

        if let Some(value) = table.get("distribution") {
            let dist = value
                .as_table()
                .ok_or_else(|| invalid("distribution", "expected a table"))?;
            toml_fields::check_keys(dist, "distribution.", &["include"])?;
            let include = toml_fields::required(
                dist,
                "distribution.",
                "include",
                "an array",
                Value::as_array,
            )?;

            if include.is_empty() || include.iter().any(|v| v.as_str().is_none_or(str::is_empty)) {
                return Err(invalid(
                    "distribution.include",
                    "expected a nonempty list of paths",
                ));
            }
        }

        let name = toml_fields::required(package, "package.", "name", "a string", Value::as_str)?;

        if !valid_package_name(name)
            && name
                .parse::<crate::registry::QualifiedPackageName>()
                .is_err()
        {
            return Err(invalid(
                "package.name",
                "expected a lowercase ASCII name with optional digits and single hyphens \
                between parts",
            ));
        }

        let version =
            toml_fields::required(package, "package.", "version", "a string", Value::as_str)?;
        let version = Version::parse(version).map_err(|error| {
            invalid(
                "package.version",
                format!("expected a SemVer version ({error})"),
            )
        })?;

        let build = toml_fields::required(&table, "", "build", "a table", Value::as_table)?;
        let build = parse_build(build, "build.")?;

        if name.contains('/') && matches!(build, BuildKind::Executable { .. }) {
            return Err(invalid("package.name", "qualified names require a library"));
        }

        let name = name.to_owned();
        let profiles = crate::project::profile::parse(&table)?;
        let overrides = super::super::overrides::parse(&table)?;
        let mut adapter_dependencies = BTreeMap::new();
        let adapters = parse_adapters(&table, &mut adapter_dependencies)?;
        let mut dev_dependencies = BTreeMap::new();

        if let Some(value) = table.get("dev-dependencies") {
            if matches!(build, BuildKind::Executable { .. }) {
                return Err(invalid("dev-dependencies", "requires a library project"));
            }

            let entries = value
                .as_table()
                .ok_or_else(|| invalid("dev-dependencies", "expected a table"))?;

            for (name, value) in entries {
                let request = parse_dependency("dev-dependencies", name, value)?;

                if value
                    .get("registry")
                    .and_then(Value::as_str)
                    .is_some_and(|s| s.starts_with("https://"))
                {
                    return Err(invalid(
                        format!("dev-dependencies.{name}.registry"),
                        "use a registry alias for test dependencies",
                    ));
                }

                if adapters.contains_key(name) {
                    return Err(invalid(
                        format!("dev-dependencies.{name}"),
                        "test dependencies cannot use adapters",
                    ));
                }

                dev_dependencies.insert(name.clone(), request);
            }
        }

        let (sources, features, dependencies) =
            super::targets::select(table, "", Some(&build), |mut variant, sources| {
                let features = super::features::Spec::parse(&mut variant, "", Some(&build))?;
                let dependencies = parse_dependencies(&variant)?;

                if let Some(name) = dev_dependencies
                    .keys()
                    .find(|name| dependencies.contains_key(*name))
                {
                    return Err(invalid(
                        format!("dev-dependencies.{name}"),
                        "already a normal dependency",
                    ));
                }

                Ok::<_, ManifestProblem>((sources, features, dependencies))
            })?;

        Ok(Self {
            overrides,
            sources,
            profiles,
            features,
            name,
            version,
            build,
            dependencies,
            dev_dependencies,
            adapter_dependencies,
            adapters,
        })
    }
}

fn parse_build(table: &Table, prefix: &str) -> Result<BuildKind, ManifestProblem> {
    let kind = toml_fields::required(table, prefix, "kind", "a string", Value::as_str)?;

    if toml_fields::required(
        table,
        prefix,
        "cpp-standard",
        "an integer",
        Value::as_integer,
    )? != 20
    {
        return Err(invalid(
            format!("{prefix}cpp-standard"),
            "only C++20 is supported",
        ));
    }

    match kind {
        "executable" => {
            toml_fields::check_keys(table, prefix, &["kind", "cpp-standard", "target"])?;

            let target = match table.get("target") {
                Some(_) => build_name(table, prefix, "target", false)?,
                None => "app".to_owned(),
            };

            Ok(BuildKind::Executable { target })
        }

        "header-only" => {
            toml_fields::check_keys(table, prefix, &["kind", "cpp-standard", "include-dir"])?;
            let include_dir =
                toml_fields::required(table, prefix, "include-dir", "a string", Value::as_str)?;

            if include_dir != "." && !include_dir.split('/').all(valid_build_name) {
                return Err(invalid(
                    format!("{prefix}include-dir"),
                    "expected a relative include directory without traversal",
                ));
            }

            Ok(BuildKind::HeaderOnly {
                include_dir: include_dir.to_owned(),
            })
        }

        "cmake-interface" if prefix.starts_with("adapters.") => {
            toml_fields::check_keys(
                table,
                prefix,
                &[
                    "kind",
                    "cpp-standard",
                    "cmake-package",
                    "target",
                    "cmake-options",
                ],
            )?;
            Ok(BuildKind::CmakeInterface {
                cmake_package: build_name(table, prefix, "cmake-package", false)?,
                target: build_name(table, prefix, "target", true)?,
                cmake_options: parse_cmake_options(table, prefix)?,
            })
        }

        "library" | "cmake-library" => {
            if kind == "library" {
                toml_fields::check_keys(table, prefix, &["kind", "cpp-standard", "linkage"])?;
            } else {
                toml_fields::check_keys(
                    table,
                    prefix,
                    &[
                        "kind",
                        "cpp-standard",
                        "linkage",
                        "cmake-package",
                        "target",
                        "cmake-options",
                    ],
                )?;
            }
            let mut linkage = Vec::new();

            if let Some(value) = table.get("linkage") {
                let key = format!("{prefix}linkage");
                let Some(values) = value.as_array().filter(|v| !v.is_empty()) else {
                    return Err(invalid(key, "expected a nonempty array"));
                };

                for value in values {
                    let mode = super::Linkage::parse(value, &key)?;

                    if linkage.contains(&mode) {
                        return Err(invalid(key, "duplicate linkage"));
                    }

                    linkage.push(mode);
                }
            } else {
                linkage.push(super::Linkage::Static);
            }

            if kind == "library" {
                return Ok(BuildKind::Library { linkage });
            }

            Ok(BuildKind::CmakeLibrary {
                linkage,
                cmake_package: build_name(table, prefix, "cmake-package", false)?,
                target: build_name(table, prefix, "target", true)?,
                cmake_options: parse_cmake_options(table, prefix)?,
            })
        }

        _ => Err(invalid(
            format!("{prefix}kind"),
            "expected executable, header-only, library or cmake-library",
        )),
    }
}

fn build_name(
    table: &Table,
    prefix: &str,
    field: &str,
    allow_namespace: bool,
) -> Result<String, ManifestProblem> {
    let name = toml_fields::required(table, prefix, field, "a string", Value::as_str)?;

    let valid = if allow_namespace {
        name.split("::").all(valid_build_name)
    } else {
        valid_build_name(name)
    };

    if !valid {
        return Err(invalid(
            format!("{prefix}{field}"),
            "expected a valid CMake name",
        ));
    }

    Ok(name.to_owned())
}

fn valid_build_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        && bytes
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'+' | b'-'))
}

fn parse_adapters(
    table: &Table,
    edges: &mut BTreeMap<String, Vec<String>>,
) -> Result<BTreeMap<String, BuildKind>, ManifestProblem> {
    let Some(value) = table.get("adapters") else {
        return Ok(BTreeMap::new());
    };

    let adapters = value
        .as_table()
        .ok_or_else(|| invalid("adapters", "expected a table"))?;
    let mut result = BTreeMap::new();

    for (name, value) in adapters {
        let field = format!("adapters.{name}");

        if !valid_package_name(name) {
            return Err(invalid(&field, "expected a valid package name"));
        }

        let table = value
            .as_table()
            .ok_or_else(|| invalid(&field, "expected a table"))?;
        let prefix = format!("{field}.");
        let mut recipe = table.clone();

        if matches!(
            table.get("kind").and_then(Value::as_str),
            Some("cmake-library" | "cmake-interface")
        ) {
            let names = super::features::names(table, &prefix, "dependencies")?;

            if names.contains(name) {
                return Err(invalid(
                    format!("{prefix}dependencies"),
                    "adapter cannot depend on itself",
                ));
            }

            if !names.is_empty() {
                edges.insert(name.clone(), names.into_iter().collect());
            }

            recipe.remove("dependencies");
        }

        let build = parse_build(&recipe, &prefix)?;

        if matches!(
            build,
            BuildKind::Executable { .. } | BuildKind::Library { .. }
        ) {
            return Err(invalid(
                format!("{field}.kind"),
                "expected header-only, cmake-interface or cmake-library",
            ));
        }

        result.insert(name.clone(), build);
    }

    Ok(result)
}

pub(super) fn parse_cmake_options(
    table: &Table,
    prefix: &str,
) -> Result<BTreeMap<String, bool>, FieldError> {
    let Some(value) = table.get("cmake-options") else {
        return Ok(BTreeMap::new());
    };

    let options = value
        .as_table()
        .ok_or_else(|| FieldError::new(format!("{prefix}cmake-options"), "expected a table"))?;
    let mut result = BTreeMap::new();

    for (name, value) in options {
        let field = format!("{prefix}cmake-options.{name}");
        let mut bytes = name.bytes();
        let valid = bytes
            .next()
            .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
            && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');

        if !valid {
            return Err(FieldError::new(&field, "expected a CMake option name"));
        }

        if name.starts_with("CMAKE_")
            || name.starts_with("DEPBOLT_")
            || matches!(name.as_str(), "BUILD_SHARED_LIBS" | "BUILD_TESTING")
        {
            return Err(FieldError::new(&field, "option is managed by depbolt"));
        }

        let enabled = value
            .as_bool()
            .ok_or_else(|| FieldError::new(&field, "expected a boolean"))?;
        result.insert(name.clone(), enabled);
    }

    Ok(result)
}

fn parse_dependencies(table: &Table) -> Result<BTreeMap<String, Dependency>, ManifestProblem> {
    let Some(value) = table.get("dependencies") else {
        return Ok(BTreeMap::new());
    };

    let dependencies = value
        .as_table()
        .ok_or_else(|| invalid("dependencies", "expected a table"))?;

    dependencies
        .iter()
        .map(|(name, value)| {
            let dependency = parse_dependency("dependencies", name, value)?;

            if let Dependency::Registry { registry, .. } = &dependency
                && registry.starts_with("https://")
                && value.get("registry").is_some()
                && !table.contains_key("distribution")
            {
                return Err(invalid(
                    format!("dependencies.{name}.registry"),
                    "use a registry alias outside a distribution manifest",
                ));
            }

            Ok((name.clone(), dependency))
        })
        .collect()
}

fn parse_dependency(
    section: &str,
    name: &str,
    value: &Value,
) -> Result<Dependency, ManifestProblem> {
    let field = format!("{section}.{name}");

    if name.contains('/') {
        name.parse::<crate::registry::QualifiedPackageName>()
            .map_err(|error| invalid(&field, error.to_string()))?;

        if let Some(table) = value.as_table()
            && table.contains_key("registry")
        {
            return Ok(parse_registry_request(&field, table)?);
        }

        let text = if let Some(table) = value.as_table() {
            let prefix = format!("{field}.");
            toml_fields::check_keys(table, &prefix, &["version"])?;
            toml_fields::required(table, &prefix, "version", "a string", Value::as_str)?
        } else {
            value
                .as_str()
                .ok_or_else(|| invalid(&field, "expected a version or table"))?
        };

        return Ok(Dependency::Registry {
            registry: crate::registry::DEFAULT_REGISTRY.to_owned(),
            version: VersionRequirement::parse(text)
                .map_err(|error| invalid(format!("{field}.version"), error.to_string()))?,
        });
    }

    if !valid_package_name(name) {
        return Err(invalid(field, "expected a valid package name"));
    }

    let table = value
        .as_table()
        .ok_or_else(|| invalid(&field, "expected a table"))?;

    if table.contains_key("registry") || table.contains_key("version") {
        return Ok(parse_registry_request(&field, table)?);
    }

    if table.contains_key("path") {
        toml_fields::check_keys(table, &format!("{field}."), &["path"])?;
        return Ok(Dependency::Path(parse_path_request(&field, table)?));
    }

    toml_fields::check_keys(
        table,
        &format!("{field}."),
        &["git", "tag", "branch", "commit"],
    )?;
    Ok(Dependency::Git(parse_git_request(&field, table)?))
}

pub(crate) fn parse_path_request(field: &str, table: &Table) -> Result<String, FieldError> {
    let prefix = format!("{field}.");
    let path = toml_fields::required(table, &prefix, "path", "a string", Value::as_str)?;

    if path.trim().is_empty()
        || path.chars().any(char::is_control)
        || Path::new(path).is_absolute()
        || path
            .split('/')
            .next()
            .is_some_and(|part| part.contains(':'))
    {
        return Err(FieldError::new(
            format!("{prefix}path"),
            "expected a non-empty relative package path without control characters",
        ));
    }

    Ok(path.to_owned())
}

pub(crate) fn parse_git_request(field: &str, table: &Table) -> Result<GitDependency, FieldError> {
    let prefix = format!("{field}.");
    let git = toml_fields::required(table, &prefix, "git", "a string", Value::as_str)?;

    if git.trim().is_empty() || git.chars().any(char::is_control) {
        return Err(FieldError::new(
            format!("{prefix}git"),
            "expected a non-empty Git location without control characters",
        ));
    }

    let mut keys = ["tag", "branch", "commit"]
        .into_iter()
        .filter(|key| table.contains_key(*key));
    let key = keys
        .next()
        .filter(|_| keys.next().is_none())
        .ok_or_else(|| FieldError::new(field, "expected exactly one of tag, branch, or commit"))?;

    let revision = toml_fields::required(table, &prefix, key, "a string", Value::as_str)?;

    let reference = match key {
        "commit" => {
            if !is_full_git_id(revision) {
                return Err(FieldError::new(
                    format!("{prefix}commit"),
                    "expected a full Git commit hash (40 or 64 hexadecimal characters)",
                ));
            }

            GitReference::Commit(revision.to_owned())
        }

        "tag" | "branch" => {
            if revision.is_empty()
                || revision
                    .chars()
                    .any(|character| character.is_whitespace() || character.is_control())
            {
                return Err(FieldError::new(
                    format!("{prefix}{key}"),
                    "expected a non-empty Git reference without whitespace or control characters",
                ));
            }

            if key == "tag" {
                GitReference::Tag(revision.to_owned())
            } else {
                GitReference::Branch(revision.to_owned())
            }
        }

        _ => unreachable!("only supported Git reference fields are selected"),
    };

    Ok(GitDependency {
        git: git.to_owned(),
        reference,
    })
}

pub(crate) fn parse_registry_request(field: &str, table: &Table) -> Result<Dependency, FieldError> {
    let prefix = format!("{field}.");
    toml_fields::check_keys(table, &prefix, &["version", "registry"])?;
    let registry = toml_fields::required(table, &prefix, "registry", "a string", Value::as_str)?;

    if !(valid_package_name(registry)
        || field.contains('/') && crate::registry::registry_url(registry).is_ok())
    {
        return Err(FieldError::new(
            format!("{prefix}registry"),
            "expected a valid registry name",
        ));
    }

    let version = toml_fields::required(table, &prefix, "version", "a string", Value::as_str)?;
    let version = VersionRequirement::parse(version)
        .map_err(|error| FieldError::new(format!("{prefix}version"), error.to_string()))?;

    Ok(Dependency::Registry {
        registry: registry.to_owned(),
        version,
    })
}

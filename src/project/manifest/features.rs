use std::collections::{BTreeMap, BTreeSet};
use std::io;

use toml::{Table, Value};

use super::{BuildKind, Linkage, parse, valid_package_name};
use crate::toml_fields::{self, FieldError};

pub(crate) type Names = BTreeSet<String>;
pub(crate) type Options = BTreeMap<String, bool>;
pub(crate) type Requests = BTreeMap<String, Request>;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Request {
    pub names: Names,
    pub defaults: bool,
    pub linkage: Linkage,
}

pub(crate) fn merge(requests: &mut Requests, name: &str, other: Request) -> io::Result<bool> {
    let Some(current) = requests.get_mut(name) else {
        requests.insert(name.to_owned(), other);
        return Ok(true);
    };

    if current.linkage != other.linkage {
        return Err(io::Error::other(format!(
            "conflicting linkage for {name:?}: static and shared"
        )));
    }

    Ok(current.merge_features(other))
}

impl Request {
    fn merge_features(&mut self, other: Self) -> bool {
        let before = (self.names.len(), self.defaults);
        self.names.extend(other.names);
        self.defaults |= other.defaults;
        before != (self.names.len(), self.defaults)
    }
}

pub(crate) fn request(requests: &Requests, name: &str) -> Request {
    requests.get(name).cloned().unwrap_or_else(|| Request {
        defaults: true,
        linkage: Linkage::Static,
        names: Names::new(),
    })
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Plan {
    pub names: Names,
    pub options: Options,
    pub requests: Requests,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Feature {
    pub default: bool,
    pub dependencies: Names,
    pub options: Options,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Spec {
    pub definitions: BTreeMap<String, Feature>,
    pub optional: Names,
    pub requests: Requests,
    pub fixed: Options,
}

impl Spec {
    // Remove edge modifiers before the source-specific parser checks its own keys.
    pub fn parse(
        table: &mut Table,
        prefix: &str,
        build: Option<&BuildKind>,
    ) -> Result<Self, FieldError> {
        let mut spec = Self::default();

        if let Some(deps) = table.get_mut("dependencies").and_then(Value::as_table_mut) {
            for (name, value) in deps {
                if let Some(edge) = value.as_table_mut() {
                    let field = format!("{prefix}dependencies.{name}.");

                    if boolean(edge, &field, "optional", false)? {
                        spec.optional.insert(name.clone());
                    }

                    take_request(&mut spec.requests, name, edge, &field)?;
                    edge.remove("optional");
                }
            }
        }

        let mut unused = spec.optional.clone();

        if let Some(value) = table.get("features") {
            let field = format!("{prefix}features");
            let entries = as_table(value, &field)?;

            if let Some(kind) = build
                && !matches!(kind, BuildKind::CmakeLibrary { .. })
            {
                return Err(FieldError::new(field, "features require a cmake-library"));
            }

            for (name, value) in entries {
                let key = format!("{field}.{name}");
                let feature = as_table(value, &key)?;
                let path = format!("{key}.");
                toml_fields::check_keys(
                    feature,
                    &path,
                    &["default", "dependencies", "cmake-options"],
                )?;
                let dependencies = names(feature, &path, "dependencies")?;
                let options = parse::parse_cmake_options(feature, &path)?;

                if !valid_package_name(name) || (dependencies.is_empty() && options.is_empty()) {
                    return Err(FieldError::new(
                        key,
                        "expected a valid feature name and at least one dependency or CMake option",
                    ));
                }

                for child in &dependencies {
                    if !spec.optional.contains(child) {
                        return Err(FieldError::new(
                            &key,
                            format!("{child} must be an optional dependency"),
                        ));
                    }

                    unused.remove(child);
                }

                spec.definitions.insert(
                    name.clone(),
                    Feature {
                        default: boolean(feature, &path, "default", false)?,
                        dependencies,
                        options,
                    },
                );
            }
        }

        if let Some(child) = unused.first() {
            return Err(FieldError::new(
                format!("{prefix}dependencies.{child}"),
                "optional dependency is not enabled by any feature",
            ));
        }

        if !spec.definitions.is_empty() {
            spec.fixed = match build {
                Some(BuildKind::CmakeLibrary { cmake_options, .. }) => cmake_options.clone(),
                _ => parse::parse_cmake_options(table, prefix)?,
            };
        } else if table.contains_key("cmake-options") {
            return Err(FieldError::new(
                format!("{prefix}cmake-options"),
                "requires feature definitions",
            ));
        }

        Ok(spec)
    }

    pub fn select(&self, mut requested: Request) -> io::Result<(Plan, Names)> {
        if requested.defaults {
            requested.names.extend(
                self.definitions
                    .iter()
                    .filter(|(_, f)| f.default)
                    .map(|(n, _)| n.clone()),
            );
        }

        let mut options = self.fixed.clone();
        let mut owners = BTreeMap::new();
        let mut inactive = self.optional.clone();

        for name in &requested.names {
            let feature = self
                .definitions
                .get(name)
                .ok_or_else(|| io::Error::other(format!("unknown feature {name:?}")))?;

            for child in &feature.dependencies {
                inactive.remove(child);
            }

            for (key, value) in &feature.options {
                if let Some(previous) = options.insert(key.clone(), *value)
                    && previous != *value
                {
                    let owner = owners.get(key).copied().unwrap_or("build.cmake-options");
                    return Err(io::Error::other(format!(
                        "conflicting options: {owner} requires {key}={previous}, {name} requires {key}={value}"
                    )));
                }

                owners.insert(key, name.as_str());
            }
        }

        let mut requests = self.requests.clone();
        requests.retain(|name, _| !inactive.contains(name));
        Ok((
            Plan {
                names: requested.names,
                options,
                requests,
            },
            inactive,
        ))
    }
}

fn as_table<'a>(value: &'a Value, field: &str) -> Result<&'a Table, FieldError> {
    value
        .as_table()
        .ok_or_else(|| FieldError::new(field, "expected a table"))
}

fn boolean(table: &Table, prefix: &str, key: &str, default: bool) -> Result<bool, FieldError> {
    match table.get(key) {
        None => Ok(default),
        Some(_) => toml_fields::required(table, prefix, key, "a boolean", Value::as_bool),
    }
}

pub(super) fn names(table: &Table, prefix: &str, key: &str) -> Result<Names, FieldError> {
    let mut names = Names::new();

    if table.contains_key(key) {
        for value in toml_fields::required(table, prefix, key, "an array", Value::as_array)? {
            if let Some(name) = value.as_str()
                && (valid_package_name(name)
                    || (key == "dependencies"
                        && name
                            .parse::<crate::registry::QualifiedPackageName>()
                            .is_ok()))
                && names.insert(name.to_owned())
            {
                continue;
            }

            return Err(FieldError::new(
                format!("{prefix}{key}"),
                "expected unique valid names",
            ));
        }
    }

    Ok(names)
}

fn take_request(
    requests: &mut Requests,
    name: &str,
    edge: &mut Table,
    prefix: &str,
) -> Result<(), FieldError> {
    let names = names(edge, prefix, "features")?;
    let defaults = boolean(edge, prefix, "default-features", true)?;
    edge.remove("features");
    edge.remove("default-features");

    let linkage = edge
        .remove("linkage")
        .map(|v| Linkage::parse(&v, &format!("{prefix}linkage")))
        .transpose()?
        .unwrap_or_default();

    if !names.is_empty() || !defaults || linkage == Linkage::Shared {
        requests.insert(
            name.to_owned(),
            Request {
                names,
                defaults,
                linkage,
            },
        );
    }

    Ok(())
}

pub(crate) fn read_plan(table: &mut Table, prefix: &str) -> Result<Plan, FieldError> {
    let names = names(table, prefix, "features")?;
    let options = parse::parse_cmake_options(table, prefix)?;
    table.remove("features");
    table.remove("cmake-options");
    let mut requests = Requests::new();

    if let Some(value) = table.remove("requests") {
        let field = format!("{prefix}requests");

        for (name, edge) in as_table(&value, &field)? {
            let key = format!("{field}.{name}");
            let mut edge = as_table(edge, &key)?.clone();
            let path = format!("{key}.");
            take_request(&mut requests, name, &mut edge, &path)?;
            toml_fields::check_keys(&edge, &path, &[])?;

            if !requests.contains_key(name) {
                return Err(FieldError::new(key, "empty feature request"));
            }
        }
    }

    Ok(Plan {
        names,
        options,
        requests,
    })
}

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use toml::{Table, Value};

use super::{manifest, workspace};
use crate::toml_fields::{self, FieldError};

pub(crate) type Profiles = BTreeMap<String, Profile>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Profile {
    pub override_workspace: bool,
    pub cmake_name: &'static str,
    pub project_warnings: Vec<String>,
    pub cxxflags: Vec<String>,
    pub ldflags: Vec<String>,
}

pub(crate) fn warning_flag(flag: &str) -> bool {
    matches!(
        flag,
        "-Wall" | "-Wextra" | "-Wpedantic" | "-Werror" | "-Wconversion" | "-Wshadow"
    )
}

impl Profile {
    fn builtin(name: &str) -> Option<Self> {
        let cmake_name = match name {
            "debug" => "Debug",
            "release" => "Release",
            _ => return None,
        };

        Some(Self {
            override_workspace: false,
            project_warnings: Vec::new(),
            cmake_name,
            cxxflags: Vec::new(),
            ldflags: Vec::new(),
        })
    }

    pub(crate) fn resolve(root: &Path, local: &Profiles, name: &str) -> io::Result<Self> {
        let shared = workspace::profiles_for(root)?;

        if let Some(key) = local
            .keys()
            .find(|key| shared.contains_key(*key) && !local[*key].override_workspace)
        {
            return Err(io::Error::other(format!(
                "profile {key:?} is defined in both depbolt.toml and depbolt-workspace.toml"
            )));
        }

        Self::builtin(name)
            .or_else(|| local.get(name).cloned())
            .or_else(|| shared.get(name).cloned())
            .ok_or_else(|| io::Error::other(format!("unknown profile {name:?}")))
    }
}

pub(crate) fn parse(table: &Table) -> Result<Profiles, FieldError> {
    let mut profiles = Profiles::new();

    let Some(value) = table.get("profile") else {
        return Ok(profiles);
    };

    let entries = value
        .as_table()
        .ok_or_else(|| FieldError::new("profile", "expected a table"))?;

    for (name, value) in entries {
        let field = format!("profile.{name}");

        if !manifest::valid_package_name(name) || Profile::builtin(name).is_some() {
            return Err(FieldError::new(field, "invalid or reserved profile name"));
        }

        let settings = value
            .as_table()
            .ok_or_else(|| FieldError::new(&field, "expected a table"))?;
        let prefix = format!("{field}.");
        toml_fields::check_keys(
            settings,
            &prefix,
            &[
                "inherits",
                "cxxflags",
                "ldflags",
                "project-warnings",
                "override-workspace",
            ],
        )?;
        let base = toml_fields::required(settings, &prefix, "inherits", "a string", Value::as_str)?;
        let mut profile = Profile::builtin(base).ok_or_else(|| {
            FieldError::new(format!("{prefix}inherits"), "expected debug or release")
        })?;

        if settings.contains_key("override-workspace") {
            if table.contains_key("members") {
                return Err(FieldError::new(
                    format!("{prefix}override-workspace"),
                    "only valid in a project",
                ));
            }

            profile.override_workspace = toml_fields::required(
                settings,
                &prefix,
                "override-workspace",
                "a boolean",
                Value::as_bool,
            )?;
        }

        profile.cxxflags = flags(settings, &prefix, "cxxflags")?;
        profile.ldflags = flags(settings, &prefix, "ldflags")?;
        profile.project_warnings = flags(settings, &prefix, "project-warnings")?;
        for (index, flag) in profile.project_warnings.iter().enumerate() {
            if !warning_flag(flag) {
                return Err(FieldError::new(
                    format!("{prefix}project-warnings[{index}]"),
                    "expected a supported warning option",
                ));
            }
        }
        profiles.insert(name.clone(), profile);
    }

    Ok(profiles)
}

fn flags(settings: &Table, prefix: &str, key: &str) -> Result<Vec<String>, FieldError> {
    if !settings.contains_key(key) {
        return Ok(Vec::new());
    }

    let values = toml_fields::required(settings, prefix, key, "an array", Value::as_array)?;
    let mut flags = Vec::new();

    for (index, value) in values.iter().enumerate() {
        let argument = value.as_str().unwrap_or_default();

        if argument.is_empty()
            || argument.contains(char::is_control)
            || argument.contains(';')
            || argument.contains("$<")
        {
            return Err(FieldError::new(
                format!("{prefix}{key}[{index}]"),
                "expected a nonempty argument without control characters, ';' or '$<'",
            ));
        }

        flags.push(argument.to_owned());
    }

    Ok(flags)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_definitions_in_both_manifest_formats() {
        for input in [
            "profile = false",
            "profile.custom = { inherits = 'debug', project-warnings = ['-fsanitize=address'] }",
            "profile.custom = { inherits = 'debug', project-warnings = ['-Wl,@file'] }",
            "profile.debug.inherits = 'release'",
            "profile.release.inherits = 'debug'",
            "profile.'../escape'.inherits = 'debug'",
            "profile.custom = 'debug'",
            "profile.custom.inherits = 'custom'",
            "profile.custom.cxxflags = []",
            "profile.custom = { inherits = 'debug', other = false }",
            "profile.custom = { inherits = 'debug', cxxflags = '-O1' }",
            "profile.custom = { inherits = 'debug', ldflags = [1] }",
            "profile.custom = { inherits = 'debug', cxxflags = [''] }",
            "profile.custom = { inherits = 'debug', cxxflags = ['a;b'] }",
            "profile.custom = { inherits = 'debug', cxxflags = ['$<CONFIG>'] }",
        ] {
            let table = input.parse::<Table>().unwrap();
            assert!(parse(&table).is_err(), "{input}");
        }
    }
}

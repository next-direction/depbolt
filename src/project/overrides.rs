use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;

use toml::{Table, Value};

use crate::registry::{self, QualifiedPackageName};
use crate::sources;
use crate::toml_fields::{self, FieldError};

use super::manifest;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct Rule {
    pub name: String,
    pub from: String,
    pub registry: String,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Binding {
    pub rule: Rule,
    pub source: String,
    pub target: String,
}

fn entries(
    table: &Table,
) -> Result<impl Iterator<Item = Result<(String, &Table), FieldError>>, FieldError> {
    let list = toml_fields::required(table, "", "overrides", "an array", Value::as_array)?;

    Ok(list.iter().enumerate().map(|(i, item)| {
        let field = format!("overrides[{i}]");
        let entry = item
            .as_table()
            .ok_or_else(|| FieldError::new(&field, "expected a table"))?;
        Ok((format!("{field}."), entry))
    }))
}

fn parse_rule(entry: &Table, prefix: &str) -> Result<Rule, FieldError> {
    let identifier = |key| {
        let value = toml_fields::required(entry, prefix, key, "a string", Value::as_str)?;

        if !(manifest::valid_package_name(value)
            || (key == "name" && value.parse::<QualifiedPackageName>().is_ok()))
        {
            return Err(FieldError::new(format!("{prefix}{key}"), "invalid name"));
        }

        Ok(value.to_owned())
    };

    let name = identifier("name")?;
    let from = if name.contains('/') && !entry.contains_key("from") {
        registry::DEFAULT_REGISTRY.to_owned()
    } else {
        identifier("from")?
    };

    Ok(Rule {
        name,
        from,
        registry: identifier("registry")?,
    })
}

pub(crate) fn parse(table: &Table) -> Result<Vec<Rule>, FieldError> {
    let mut rules = Vec::new();

    if table.contains_key("overrides") {
        for item in entries(table)? {
            let (prefix, entry) = item?;
            toml_fields::check_keys(entry, &prefix, &["name", "from", "registry"])?;
            rules.push(parse_rule(entry, &prefix)?);
        }
    }

    rules.sort();
    validate(rules.iter().map(|r| (&r.name, &r.from, &r.registry)))?;
    Ok(rules)
}

fn validate<'a>(
    rules: impl Iterator<Item = (&'a String, &'a String, &'a String)>,
) -> Result<(), FieldError> {
    let mut sources = BTreeSet::new();
    let mut targets = BTreeSet::new();

    for (name, source, target) in rules {
        if !sources.insert((name, source)) {
            return Err(FieldError::new(
                "overrides",
                format!("duplicate override for {name}"),
            ));
        }

        targets.insert((name, target));
    }

    if let Some((name, _)) = sources.intersection(&targets).next() {
        return Err(FieldError::new(
            "overrides",
            format!("self-reference or override chain for {name}"),
        ));
    }

    Ok(())
}

pub(crate) fn parse_locked(
    table: &Table,
    root: &Path,
    allow_remote: bool,
) -> Result<Vec<Binding>, FieldError> {
    let mut bindings = Vec::new();

    for item in entries(table)? {
        let (prefix, entry) = item?;
        toml_fields::check_keys(
            entry,
            &prefix,
            &["name", "from", "registry", "source-index", "target-index"],
        )?;
        let rule = parse_rule(entry, &prefix)?;

        if !allow_remote && rule.name.contains('/') {
            return Err(FieldError::new(&prefix, "expected a local override"));
        }

        let location = |key| {
            let value = toml_fields::required(entry, &prefix, key, "a string", Value::as_str)?;
            if rule.name.contains('/') {
                return registry::registry_url(value)
                    .map(|url| url.to_string())
                    .map_err(|error| FieldError::new(format!("{prefix}{key}"), error.to_string()));
            }

            let normalized = sources::path_directory(root, value)
                .and_then(|path| sources::relative_path(root, &path))
                .map_err(|error| FieldError::new(format!("{prefix}{key}"), error.to_string()))?;

            if normalized != value || value.chars().any(char::is_control) || value.trim().is_empty()
            {
                return Err(FieldError::new(
                    format!("{prefix}{key}"),
                    "invalid index path",
                ));
            }

            Ok(normalized)
        };

        bindings.push(Binding {
            source: location("source-index")?,
            target: location("target-index")?,
            rule,
        });
    }

    if bindings.is_empty() {
        return Err(FieldError::new(
            "overrides",
            "expected at least one override",
        ));
    }

    bindings.sort_by(|a, b| a.rule.cmp(&b.rule));
    validate(
        bindings
            .iter()
            .map(|b| (&b.rule.name, &b.source, &b.target)),
    )?;
    Ok(bindings)
}

pub(crate) fn location(
    root: &Path,
    config: &BTreeMap<String, String>,
    alias: &str,
    name: &str,
) -> io::Result<String> {
    if alias == registry::DEFAULT_REGISTRY
        || (name.contains('/')
            && config.values().any(|v| v == alias)
            && registry::registry_url(alias).is_ok())
    {
        return Ok(alias.to_owned());
    }

    let path = config
        .get(alias)
        .ok_or_else(|| io::Error::other(format!("unknown registry {alias:?}")))?;
    let remote = path.starts_with("https://");

    if remote != name.contains('/') {
        return Err(io::Error::other(format!(
            "registry {alias:?} does not match package name {name:?}"
        )));
    }

    if remote {
        return Ok(path.clone());
    }

    let directory = match root.join(path).canonicalize() {
        Ok(directory) => directory,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            sources::path_directory(root, path)?
        }
        Err(error) => return Err(error),
    };

    sources::relative_path(root, &directory)
}

pub(crate) fn bind<'a>(
    root: &Path,
    config: &BTreeMap<String, String>,
    rules: impl Iterator<Item = &'a Rule>,
) -> io::Result<Vec<Binding>> {
    let mut bindings = Vec::new();

    for rule in rules {
        bindings.push(Binding {
            rule: rule.clone(),
            source: location(root, config, &rule.from, &rule.name)?,
            target: location(root, config, &rule.registry, &rule.name)?,
        });
    }

    validate(
        bindings
            .iter()
            .map(|b| (&b.rule.name, &b.source, &b.target)),
    )
    .map_err(|error| io::Error::other(error.to_string()))?;
    Ok(bindings)
}

pub(crate) fn effective<'a>(bindings: &'a [Binding], name: &str, source: &'a str) -> &'a str {
    bindings
        .iter()
        .find(|b| b.rule.name == name && b.source == source)
        .map_or(source, |b| b.target.as_str())
}

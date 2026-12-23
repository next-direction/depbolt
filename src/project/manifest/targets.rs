use std::collections::BTreeSet;
use std::env::consts::{ARCH, OS};

use toml::{Table, Value};

use super::BuildKind;
use crate::toml_fields::{self, FieldError};

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Sources {
    pub active: BTreeSet<String>,
    pub excluded: BTreeSet<String>,
}

// Validate both possible graphs with the normal manifest/index parser. Only
// the native graph escapes this function, before any package is looked up.
pub(crate) fn select<T, E: From<FieldError>>(
    mut table: Table,
    prefix: &str,
    build: Option<&BuildKind>,
    parse: impl Fn(Table, Sources) -> Result<T, E>,
) -> Result<T, E> {
    let Some(value) = table.remove("target") else {
        return parse(table, Sources::default());
    };

    let field = format!("{prefix}target");
    let targets = value
        .as_table()
        .ok_or_else(|| FieldError::new(&field, "expected a table"))?;
    let arches = ["linux-x86_64", "linux-aarch64"];
    toml_fields::check_keys(
        targets,
        &format!("{field}."),
        &["linux", arches[0], arches[1]],
    )?;
    let native = format!("{OS}-{ARCH}");

    if !arches.contains(&native.as_str()) {
        return Err(FieldError::new(field, format!("unsupported native platform {native}")).into());
    }

    let mut selected = None;

    for arch in arches {
        let mut variant = table.clone();
        let mut sources = Sources::default();

        for (name, value) in targets {
            let key = format!("{field}.{name}");
            let block = value
                .as_table()
                .ok_or_else(|| FieldError::new(&key, "expected a table"))?;
            toml_fields::check_keys(block, &format!("{key}."), &["sources", "dependencies"])?;
            let active = name == "linux" || name == arch;

            if let Some(paths) = block.get("sources") {
                let key = format!("{key}.sources");

                if !matches!(build, Some(BuildKind::Executable { .. })) {
                    return Err(FieldError::new(key, "sources require an executable").into());
                }

                for path in paths
                    .as_array()
                    .ok_or_else(|| FieldError::new(&key, "expected an array"))?
                {
                    let path = path.as_str().filter(|p| valid_source(p)).ok_or_else(|| {
                        FieldError::new(&key, "expected a relative src/*.cpp path")
                    })?;

                    if active {
                        if !sources.active.insert(path.to_owned()) {
                            return Err(
                                FieldError::new(&key, format!("duplicate source {path}")).into()
                            );
                        }
                    } else {
                        sources.excluded.insert(path.to_owned());
                    }
                }
            }

            if active && let Some(deps) = block.get("dependencies") {
                let key = format!("{key}.dependencies");
                let deps = deps
                    .as_table()
                    .ok_or_else(|| FieldError::new(&key, "expected a table"))?;
                let merged = variant
                    .entry("dependencies")
                    .or_insert_with(|| Value::Table(Table::new()))
                    .as_table_mut()
                    .ok_or_else(|| {
                        FieldError::new(format!("{prefix}dependencies"), "expected a table")
                    })?;

                for (name, dependency) in deps {
                    if merged.insert(name.clone(), dependency.clone()).is_some() {
                        return Err(FieldError::new(
                            format!("{key}.{name}"),
                            "duplicate active dependency",
                        )
                        .into());
                    }
                }
            }
        }

        sources.excluded.retain(|p| !sources.active.contains(p));
        let result = parse(variant, sources)?;

        if arch == native {
            selected = Some(result);
        }
    }

    Ok(selected.expect("native platform was validated"))
}

fn valid_source(path: &str) -> bool {
    path.starts_with("src/")
        && path.ends_with(".cpp")
        && path.split('/').all(|part| {
            !matches!(part, "" | "." | "..")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
}

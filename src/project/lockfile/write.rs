use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::Path;

use toml_edit::{self as edit, DocumentMut};

use crate::manifest::features;
use crate::project::manifest::{Dependency, GitReference, Manifest};
use crate::resolver::DependencyGraph;
use crate::sources::PackageSource;
use crate::toml_fields::FieldError;

use super::error::LockfileProblem;
use super::{
    DIRECT_SCHEMA, GRAPH_SCHEMA, LOCKFILE_FILE_NAME, Lockfile, LockfileError, PATH_SCHEMA,
    REGISTRY_SCHEMA, read,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LockfileMode {
    Write,
    Verify,
}

impl Lockfile {
    /// Atomically writes a schema-1 `depbolt.lock` for the supplied direct resolution.
    ///
    /// Requires exactly one full commit ID per direct dependency. Does not contact Git. An
    /// existing valid schema-1 lockfile may be replaced. A graph lockfile or an invalid or
    /// unreadable file is left alone.
    /// Returns an error if the snapshot's requirements have changed on disk, the resolution is
    /// invalid, or the file cannot be written.
    pub fn write_resolved(
        project_dir: &Path,
        manifest: &Manifest,
        commits: &BTreeMap<String, String>,
    ) -> Result<(), LockfileError> {
        let path = project_dir.join(LOCKFILE_FILE_NAME);
        let result = serialize_resolution(manifest, commits, DIRECT_SCHEMA)
            .map(|document| document.to_string())
            .map_err(LockfileProblem::from)
            .and_then(|output| write_lockfile(project_dir, &path, &output, LockfileMode::Write));
        result.map_err(|problem| LockfileError { path, problem })
    }

    /// Atomically writes schema 2 through 8 from a resolved graph and the original manifest snapshot.
    /// Validates the complete graph and rechecks the manifest under the project lock. Cache
    /// repository paths are omitted. An invalid resolution or a write error preserves the old file.
    pub fn write_graph(
        project_dir: &Path,
        manifest: &Manifest,
        graph: &DependencyGraph,
    ) -> Result<(), LockfileError> {
        Self::apply_graph(project_dir, manifest, graph, LockfileMode::Write)
    }

    pub(crate) fn apply_graph(
        project_dir: &Path,
        manifest: &Manifest,
        graph: &DependencyGraph,
        mode: LockfileMode,
    ) -> Result<(), LockfileError> {
        let path = project_dir.join(LOCKFILE_FILE_NAME);
        let result = serialize_graph(project_dir, manifest, graph)
            .map_err(LockfileProblem::from)
            .and_then(|output| write_lockfile(project_dir, &path, &output, mode));
        result.map_err(|problem| LockfileError { path, problem })
    }
}

fn write_lockfile(
    project_dir: &Path,
    path: &Path,
    output: &str,
    mode: LockfileMode,
) -> Result<(), LockfileProblem> {
    let proposed = read::parse_lockfile(output, project_dir)?;

    // Use the same directory lock as manifest edits so the checked snapshot stays current.
    let lock = fs::File::open(project_dir).map_err(LockfileProblem::Write)?;
    lock.lock().map_err(LockfileProblem::Write)?;
    let current = Manifest::read_root(project_dir)
        .map_err(|error| LockfileProblem::Manifest(Box::new(error)))?;
    proposed
        .check_manifest(&current)
        .map_err(LockfileProblem::ManifestChanged)?;
    proposed
        .check_registries(project_dir)
        .map_err(|error| error.problem)?;
    let existing = read::read_lockfile(path)?;

    if mode == LockfileMode::Verify {
        return match existing {
            Some(current) if current == proposed => Ok(()),
            _ => Err(LockfileProblem::WouldChange),
        };
    }

    if let Some(current) = &existing {
        for (name, next) in &proposed.packages {
            if let PackageSource::Zot { repository, .. } = &next.source
                && let Some(previous) = current.packages.get(name)
                && previous.source.location() == repository
                && previous.registry.as_ref().map(|pin| &pin.version)
                    == next.registry.as_ref().map(|pin| &pin.version)
                && previous.source != next.source
            {
                return Err(FieldError::new(
                    format!("packages.{name}"),
                    "locked Zot release changed",
                )
                .into());
            }
        }
    }

    // A stale but valid lockfile is replaceable; an invalid one is not.
    if let Some(existing) = existing
        && existing.schema_version >= GRAPH_SCHEMA
        && proposed.schema_version == DIRECT_SCHEMA
    {
        return Err(FieldError::new(
            "schema-version",
            "cannot replace a graph lockfile with schema 1",
        )
        .into());
    }

    let write = || -> io::Result<()> {
        let mut temporary = tempfile::NamedTempFile::new_in(project_dir)?;
        temporary.write_all(output.as_bytes())?;
        temporary.as_file().sync_all()?;
        temporary.persist(path).map_err(|error| error.error)?;
        Ok(())
    };
    write().map_err(LockfileProblem::Write)
}

fn serialize_resolution(
    manifest: &Manifest,
    commits: &BTreeMap<String, String>,
    schema_version: i64,
) -> Result<DocumentMut, FieldError> {
    let mut document = DocumentMut::new();
    document.insert("schema-version", edit::value(schema_version));
    let mut dependencies = edit::Table::new();
    dependencies.set_implicit(!manifest.dependencies.is_empty());

    for (name, request) in &manifest.dependencies {
        let mut entry = edit::Table::new();
        match request {
            Dependency::Git(request) => {
                let commit = commits.get(name).ok_or_else(|| {
                    FieldError::new(format!("dependencies.{name}"), "missing resolved commit")
                })?;
                entry.insert("git", edit::value(&request.git));
                let (key, reference) = match &request.reference {
                    GitReference::Tag(tag) => ("tag", edit::value(tag)),
                    GitReference::Branch(branch) => ("branch", edit::value(branch)),
                    GitReference::Commit(id) => ("commit", edit::value(id.to_ascii_lowercase())),
                };
                entry.insert(key, reference);
                entry.insert("resolved-commit", edit::value(commit.to_ascii_lowercase()));
            }
            Dependency::Registry { version, registry } if schema_version >= REGISTRY_SCHEMA => {
                entry.insert("version", edit::value(version.to_string()));
                if registry != crate::registry::DEFAULT_REGISTRY {
                    entry.insert("registry", edit::value(registry));
                }
            }
            Dependency::Registry { .. } => {
                return Err(FieldError::new(
                    format!("dependencies.{name}"),
                    "registry dependencies are not supported by this lockfile schema",
                ));
            }
            Dependency::Path(path) => {
                if schema_version < PATH_SCHEMA || commits.contains_key(name) {
                    return Err(FieldError::new(
                        format!("dependencies.{name}"),
                        "path requirements need schema 3 without a commit",
                    ));
                }
                entry.insert("path", edit::value(path));
            }
        }
        dependencies.insert(name, edit::Item::Table(entry));
    }
    if let Some(name) = commits
        .keys()
        .find(|name| !manifest.dependencies.contains_key(*name))
    {
        return Err(FieldError::new(
            format!("dependencies.{name}"),
            "resolved commit has no manifest dependency",
        ));
    }
    document.insert("dependencies", edit::Item::Table(dependencies));
    Ok(document)
}

fn serialize_graph(
    project_dir: &Path,
    manifest: &Manifest,
    graph: &DependencyGraph,
) -> Result<String, FieldError> {
    let mut commits = BTreeMap::new();
    for name in manifest.dependencies.keys() {
        let package = graph
            .get(name)
            .ok_or_else(|| FieldError::new(format!("packages.{name}"), "missing direct package"))?;
        if let Some(commit) = package.source.commit() {
            commits.insert(name.clone(), commit.to_owned());
        }
    }
    let schema = if graph
        .iter()
        .any(|(name, p)| name.contains('/') && p.registry.is_none())
    {
        super::DEVELOPMENT_SCHEMA
    } else if graph.keys().any(|name| name.contains('/'))
        || manifest
            .overrides
            .iter()
            .any(|rule| rule.name.contains('/'))
    {
        super::ZOT_SCHEMA
    } else if !manifest.overrides.is_empty() {
        super::OVERRIDE_SCHEMA
    } else if !manifest.features.requests.is_empty()
        || graph.values().any(|p| p.plan != features::Plan::default())
    {
        super::FEATURE_SCHEMA
    } else if graph.values().any(|package| package.registry.is_some()) {
        REGISTRY_SCHEMA
    } else if graph
        .values()
        .any(|package| matches!(package.source, PackageSource::Path(_)))
    {
        PATH_SCHEMA
    } else {
        GRAPH_SCHEMA
    };
    let mut document = serialize_resolution(manifest, &commits, schema)?;
    if !manifest.overrides.is_empty() {
        let failure = |error: io::Error| FieldError::new("overrides", error.to_string());
        let root = project_dir.canonicalize().map_err(failure)?;
        let config = crate::project::config::read_config(&root.join(".depbolt/config.toml"))
            .map_err(failure)?;
        let bindings =
            crate::project::overrides::bind(&root, &config.registries, manifest.overrides.iter())
                .map_err(failure)?;
        let mut rules = edit::ArrayOfTables::new();

        for binding in bindings {
            let mut rule = edit::Table::new();
            rule.insert("name", edit::value(binding.rule.name));
            if binding.rule.from != crate::registry::DEFAULT_REGISTRY {
                rule.insert("from", edit::value(binding.rule.from));
            }

            rule.insert("registry", edit::value(binding.rule.registry));
            rule.insert("source-index", edit::value(binding.source));
            rule.insert("target-index", edit::value(binding.target));
            rules.push(rule);
        }

        document.insert("overrides", edit::Item::ArrayOfTables(rules));
    }

    write_requests(document.as_table_mut(), &manifest.features.requests);
    let mut packages = edit::Table::new();
    packages.set_implicit(!graph.is_empty());
    for (name, package) in graph {
        let mut entry = edit::Table::new();
        if let Some(pin) = &package.registry {
            entry.insert("index", edit::value(&pin.index));
            entry.insert("version", edit::value(pin.version.to_string()));
        }

        match &package.source {
            PackageSource::Git { git, commit } => {
                entry.insert("git", edit::value(git));
                entry.insert("resolved-commit", edit::value(commit.to_ascii_lowercase()));
            }
            PackageSource::Zot {
                manifest_digest,
                archive_digest,
                ..
            } => {
                entry.insert("manifest-digest", edit::value(manifest_digest));
                entry.insert("archive-digest", edit::value(archive_digest));
            }
            PackageSource::Path(path) => {
                entry.insert("path", edit::value(path));
            }
        }
        if let Some(pin) = &package.registry {
            if !pin.requirements.keys().eq(package.dependencies.iter()) {
                return Err(FieldError::new(
                    format!("packages.{name}.dependencies"),
                    "inconsistent registry edges",
                ));
            }

            if !pin.registries.is_empty() {
                let mut registries = edit::InlineTable::new();

                for (child, url) in &pin.registries {
                    registries.insert(child, edit::Value::from(url.as_str()));
                }

                entry.insert("registries", edit::value(registries));
            }

            let mut dependencies = edit::InlineTable::new();

            for (child, request) in &pin.requirements {
                dependencies.insert(child, edit::Value::from(request.to_string()));
            }

            entry.insert("dependencies", edit::value(dependencies));
        } else {
            let dependencies: edit::Array =
                package.dependencies.iter().map(String::as_str).collect();
            entry.insert("dependencies", edit::value(dependencies));
        }

        let plan = &package.plan;

        if !plan.names.is_empty() {
            entry.insert(
                "features",
                edit::value(
                    plan.names
                        .iter()
                        .map(String::as_str)
                        .collect::<edit::Array>(),
                ),
            );
        }

        if !plan.options.is_empty() {
            let mut options = edit::InlineTable::new();

            for (key, value) in &plan.options {
                options.insert(key, edit::Value::from(*value));
            }

            entry.insert("cmake-options", edit::value(options));
        }

        write_requests(&mut entry, &plan.requests);
        packages.insert(name, edit::Item::Table(entry));
    }
    document.insert("packages", edit::Item::Table(packages));
    Ok(document.to_string())
}

fn write_requests(table: &mut edit::Table, requests: &features::Requests) {
    if requests.is_empty() {
        return;
    }

    let mut entries = edit::InlineTable::new();

    for (name, request) in requests {
        let mut entry = edit::InlineTable::new();
        let names: edit::Array = request.names.iter().map(String::as_str).collect();
        entry.insert("features", edit::Value::Array(names));
        entry.insert("default-features", edit::Value::from(request.defaults));
        if request.linkage == crate::manifest::Linkage::Shared {
            entry.insert("linkage", edit::Value::from("shared"));
        }

        entries.insert(name, edit::Value::InlineTable(entry));
    }

    table.insert("requests", edit::value(entries));
}

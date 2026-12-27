use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::project::manifest::{BuildKind, MANIFEST_FILE_NAME, Manifest};

use super::PackageBuildPermission;
use super::cmake::{self, BuildInputs, InstalledLibrary};
use super::identity::Identities;
use super::sandbox::Isolation;
use super::sources::PreparedPackage;
use super::toolchain::Toolchain;
use crate::project::profile::Profile;

enum Artifact {
    Headers(PathBuf),
    Library(InstalledLibrary),
}

pub(super) struct Directories<'a> {
    pub project: &'a Path,
    pub isolation: Isolation,
    pub comparisons: &'a Path,
    pub inputs: &'a Path,
    pub logs: &'a Path,
    pub workspace: &'a Path,
    pub cache: &'a Path,
}

pub(super) fn build_packages(
    packages: &BTreeMap<String, PreparedPackage>,
    manifest: &Manifest,
    toolchain: &Toolchain,
    directories: Directories<'_>,
    permission: PackageBuildPermission,
    profile: &Profile,
    identities: &mut Identities,
) -> io::Result<(BuildInputs, Option<BuildInputs>)> {
    let isolation = directories.isolation;
    let kinds = check_packages(
        directories.project,
        packages,
        &manifest.adapters,
        permission,
    )?;
    let order = build_order(packages)?;
    let mut artifacts = Vec::new();

    for name in order {
        let package = &packages[name];
        let file_name = name.replace('/', "+");
        let comparison = identities.package(name, package, &kinds[name])?;

        let artifact = match &kinds[name] {
            BuildKind::HeaderOnly { include_dir } => {
                let root = if isolation == Isolation::Host && package.source.commit().is_some() {
                    super::cache::stage(&package.directory, directories.inputs, name)?
                } else {
                    package.directory.clone()
                };

                Artifact::Headers(root.join(include_dir))
            }

            kind @ (BuildKind::CmakeInterface { .. }
            | BuildKind::CmakeLibrary { .. }
            | BuildKind::Library { .. }) => {
                let inputs = inputs_for(isolation, &artifacts, &reachable(packages, name));
                let directory = directories.workspace.join(&file_name);
                let mut library = InstalledLibrary::new(
                    name,
                    kind,
                    package.linkage,
                    &directory,
                    directories.logs,
                );
                let build = || {
                    eprintln!("Building dependency {name:?} from {}", package.source);
                    cmake::build_library(
                        toolchain,
                        &package.directory,
                        &directory,
                        &library,
                        &inputs,
                        profile,
                    )
                    .map_err(|error| io::Error::other(format!("dependency {name:?}: {error}")))
                };

                let history = directories.comparisons.join(format!("{file_name}.inputs"));

                if isolation == Isolation::Bubblewrap
                    && !matches!(package.source, crate::project::PackageSource::Zot { .. })
                {
                    identities.bypass(name);
                    build()?;
                } else if library.interface {
                    eprintln!("Cache bypass {name}: interface target without compiler evidence");
                    identities.bypass(name);
                    build()?;
                } else if let Some(key) = identities.cache_key(name) {
                    let cache = super::cache::Cache::open(directories.cache)?;

                    if !cache.resolve(key, name, &directory, || {
                        eprintln!("  {name}: {}", comparison.explain(&history));
                        build()?;
                        Ok(tracked_inputs(
                            toolchain,
                            &directory,
                            &package.directory,
                            &inputs,
                        ))
                    })? {
                        identities.bypass(name);
                    }
                } else {
                    eprintln!("Cache bypass {name}: incomplete input identity");
                    build()?;
                }

                if isolation == Isolation::Host {
                    library.prefix =
                        super::cache::stage(&library.prefix, directories.inputs, name)?;
                }

                comparison.save(&history);
                Artifact::Library(library)
            }

            BuildKind::Executable { .. } => unreachable!("package kinds were checked"),
        };

        artifacts.push((name, artifact));
    }

    let names = packages.keys().map(String::as_str).collect();
    let all = inputs_for(isolation, &artifacts, &names);

    if manifest
        .dev_dependencies
        .keys()
        .all(|name| !packages.contains_key(name))
    {
        return Ok((all, None));
    }

    let mut production = BTreeSet::new();

    for name in manifest.dependencies.keys() {
        if !manifest.dev_dependencies.contains_key(name) {
            production.insert(name.as_str());
            production.extend(reachable(packages, name));
        }
    }

    Ok((inputs_for(isolation, &artifacts, &production), Some(all)))
}

fn build_order(packages: &BTreeMap<String, PreparedPackage>) -> io::Result<Vec<&str>> {
    let mut remaining: BTreeSet<&str> = packages.keys().map(String::as_str).collect();
    let mut order = Vec::new();

    while let Some(name) = remaining.iter().copied().find(|name| {
        packages[*name]
            .dependencies
            .iter()
            .all(|child| !remaining.contains(child.as_str()))
    }) {
        remaining.remove(name);
        order.push(name);
    }

    if !remaining.is_empty() {
        return Err(io::Error::other(format!(
            "dependency cycle blocks packages {remaining:?}"
        )));
    }

    Ok(order)
}

// Ninja records the compiler's actual include graph. Undeclared headers
// outside the package, its dependencies or the system must prevent reuse.
fn tracked_inputs(
    toolchain: &Toolchain,
    directory: &Path,
    source: &Path,
    inputs: &BuildInputs,
) -> bool {
    let work = directory.join("work");
    let mut command = Command::new(&toolchain.ninja.path);
    command.current_dir(&work);

    if inputs.isolation == Isolation::Bubblewrap {
        if !work.canonicalize().is_ok_and(|path| path == work) {
            return false;
        }

        command.arg("-C").arg(&work);
        let sandbox = super::sandbox::Sandbox::new(inputs, directory, source);

        if sandbox.wrap(&mut command).is_err() {
            return false;
        }
    }

    let Ok(output) = command.args(["-t", "deps"]).output() else {
        return false;
    };

    let Ok(deps) = std::str::from_utf8(&output.stdout) else {
        return false;
    };

    if !output.status.success() || !deps.contains(": #deps ") || deps.contains("(STALE)") {
        return false;
    }

    let mut seen = false;

    for file in deps.lines().filter_map(|line| line.strip_prefix("    ")) {
        let Ok(path) = work.join(file).canonicalize() else {
            return false;
        };

        seen = true;

        if let Ok(local) = path.strip_prefix(source) {
            if local.starts_with("build")
                || local.starts_with(".depbolt")
                || local.starts_with(".git")
            {
                return false;
            }

            continue;
        }

        if !path.starts_with(&work)
            && !path.starts_with("/usr/include")
            && !path.starts_with("/usr/lib")
            && !inputs.includes.iter().any(|dir| path.starts_with(dir))
            && !inputs
                .libraries
                .iter()
                .any(|lib| path.starts_with(&lib.prefix))
        {
            return false;
        }
    }

    seen
}

fn check_packages<'a>(
    project: &Path,
    packages: &'a BTreeMap<String, PreparedPackage>,
    adapters: &BTreeMap<String, BuildKind>,
    permission: PackageBuildPermission,
) -> io::Result<BTreeMap<&'a str, BuildKind>> {
    let mut kinds = BTreeMap::new();
    let mut cmake_packages = BTreeSet::new();
    let mut cmake_targets = BTreeSet::new();

    for name in adapters.keys() {
        if !packages.contains_key(name) {
            return Err(io::Error::other(format!(
                "adapter {name:?}: package is absent from the dependency graph"
            )));
        }
    }

    for (name, package) in packages {
        let error = |message: &str| io::Error::other(format!("dependency {name:?}: {message}"));
        let mut build = package_build(&package.directory, adapters.get(name))
            .map_err(|problem| error(&problem.to_string()))?;

        if let BuildKind::CmakeLibrary { cmake_options, .. } = &mut build {
            cmake_options.extend(package.feature_options.clone());
        }

        match &build {
            BuildKind::HeaderOnly { include_dir } => {
                let directory = package.directory.join(include_dir);

                if !directory.is_dir() {
                    return Err(error(&format!(
                        "{}: expected an include directory",
                        directory.display()
                    )));
                }
            }

            kind @ (BuildKind::CmakeInterface { .. }
            | BuildKind::CmakeLibrary { .. }
            | BuildKind::Library { .. }) => {
                let permission = if permission == PackageBuildPermission::Workspace
                    && matches!(package.source, crate::project::PackageSource::Path(_))
                    && super::grants::allowed(project, name, &package.directory)?
                {
                    PackageBuildPermission::Allow
                } else {
                    permission
                };

                cmake::check_library(&package.directory, kind, permission, false)
                    .map_err(|problem| error(&problem.to_string()))?;
                let (cmake_package, target) = cmake::library_names(name, kind);
                if !cmake_packages.insert(cmake_package.clone()) {
                    return Err(error(&format!("duplicate CMake package {cmake_package:?}")));
                }

                if !cmake_targets.insert(target.clone()) {
                    return Err(error(&format!("duplicate CMake target {target:?}")));
                }
            }

            BuildKind::Executable { .. } => {
                return Err(error(
                    "expected a header-only, library or cmake-library package",
                ));
            }
        }

        kinds.insert(name.as_str(), build);
    }

    Ok(kinds)
}

fn package_build(directory: &Path, adapter: Option<&BuildKind>) -> io::Result<BuildKind> {
    match fs::symlink_metadata(directory.join(MANIFEST_FILE_NAME)) {
        Ok(metadata) if metadata.is_file() => {
            if adapter.is_some() {
                return Err(io::Error::other(
                    "adapter conflicts with the package manifest",
                ));
            }

            let manifest = Manifest::read(directory).map_err(io::Error::other)?;

            if !manifest.adapters.is_empty() {
                return Err(io::Error::other(
                    "adapters are only supported in the root manifest",
                ));
            }

            Ok(manifest.build)
        }

        Ok(_) => Err(io::Error::other("expected a regular depbolt.toml")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => adapter
            .cloned()
            .ok_or_else(|| io::Error::other("missing depbolt.toml; provide an explicit adapter")),

        Err(error) => Err(error),
    }
}

fn reachable<'a>(packages: &'a BTreeMap<String, PreparedPackage>, name: &str) -> BTreeSet<&'a str> {
    let mut result = BTreeSet::new();
    let mut pending: Vec<_> = packages[name]
        .dependencies
        .iter()
        .map(String::as_str)
        .collect();

    while let Some(child) = pending.pop() {
        if result.insert(child) {
            pending.extend(packages[child].dependencies.iter().map(String::as_str));
        }
    }

    result
}

fn inputs_for(
    isolation: Isolation,
    artifacts: &[(&str, Artifact)],
    names: &BTreeSet<&str>,
) -> BuildInputs {
    let mut headers = BTreeMap::new();
    let mut libraries = Vec::new();

    for (name, artifact) in artifacts {
        if !names.contains(name) {
            continue;
        }

        match artifact {
            Artifact::Headers(directory) => {
                headers.insert(*name, directory.clone());
            }

            Artifact::Library(library) => {
                libraries.push(library.clone());
            }
        }
    }

    BuildInputs {
        isolation,
        includes: headers.into_values().collect(),
        libraries,
    }
}

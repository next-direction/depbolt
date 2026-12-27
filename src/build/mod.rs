use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::project::lockfile::Lockfile;
use crate::project::manifest::BuildKind;
use crate::project::profile::Profile;
use crate::project::{self, Project};
use crate::sources::locked::{self, Scope};

use self::sandbox::Isolation;
use self::toolchain::{Compiler, Toolchain};

pub(crate) mod cache;
mod cmake;
mod dependencies;
mod editor;
pub(crate) mod grants;
mod identity;
mod runtime;
mod sandbox;
/// Preparation of locked Zot, Git and path package sources.
pub mod sources;
/// Discovery and version validation of the installed build tools.
pub mod toolchain;

const OWNER: &str = "depbolt-build-v1\n";

/// Authorization to execute dependency CMake build and install scripts.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PackageBuildPermission {
    Deny,
    /// Consult explicit per-user workspace grants for local members only.
    Workspace,
    Allow,
}

/// Builds a project in the managed Debug profile.
///
/// Dependencies require a cache root and are accessed offline. CMake libraries require
/// explicit permission to execute their configure, build and install scripts.
/// Returns the executable, library prefix or public header directory.
/// Errors include invalid project metadata, filesystem conflicts, unsupported toolchains and failed CMake processes.
/// A Zot dependency requires Bubblewrap for the whole graph. The returned
/// application runs with the caller's permissions when executed separately.
/// The project manifest, lockfile and native CMake configuration are preserved.
pub fn build_project(
    start: &Path,
    cache_root: Option<&Path>,
    permission: PackageBuildPermission,
) -> io::Result<PathBuf> {
    build_project_locked(
        start,
        cache_root,
        permission,
        "debug",
        Compiler::Gcc,
        false,
        false,
    )
    .map(|(artifact, _lock)| artifact)
}

/// Builds and executes the managed CTest suite under the project lock.
///
/// The same source and permission checks as for a normal build apply.
/// Returns an error if building or running any test fails.
pub fn test_project(
    start: &Path,
    cache_root: Option<&Path>,
    permission: PackageBuildPermission,
) -> io::Result<()> {
    test_project_with_profile(start, cache_root, permission, "debug", Compiler::Gcc, false)
}

pub(crate) fn test_project_with_profile(
    start: &Path,
    cache_root: Option<&Path>,
    permission: PackageBuildPermission,
    profile: &str,
    compiler: Compiler,
    export: bool,
) -> io::Result<()> {
    build_project_for(
        start,
        cache_root,
        permission,
        profile,
        compiler,
        BuildPurpose::Test,
        export,
    )
    .map(|_| ())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BuildPurpose {
    Build,
    Application,
    Test,
}

#[derive(Clone, Copy)]
struct BuildOptions<'a> {
    profile: &'a Profile,
    purpose: BuildPurpose,
    export: bool,
}

// Retain the project lock until the caller has finished using the build result.
pub(crate) fn build_project_locked(
    start: &Path,
    cache_root: Option<&Path>,
    permission: PackageBuildPermission,
    profile: &str,
    compiler: Compiler,
    run: bool,
    export: bool,
) -> io::Result<(PathBuf, File)> {
    build_project_for(
        start,
        cache_root,
        permission,
        profile,
        compiler,
        if run {
            BuildPurpose::Application
        } else {
            BuildPurpose::Build
        },
        export,
    )
    .map(|built| (built.artifact, built.lock))
}

struct BuiltProject {
    artifact: PathBuf,
    libraries: Vec<PathBuf>,
    lock: File,
}

fn build_project_for(
    start: &Path,
    cache_root: Option<&Path>,
    permission: PackageBuildPermission,
    name: &str,
    compiler: Compiler,
    purpose: BuildPurpose,
    export: bool,
) -> io::Result<BuiltProject> {
    let (project, lock) = lock_project(start)?;

    let kind = &project.manifest.build;

    if !matches!(kind, BuildKind::Executable { .. }) && purpose == BuildPurpose::Application {
        return Err(io::Error::other(
            "run and install require an executable project",
        ));
    }

    match kind {
        BuildKind::HeaderOnly { include_dir } => {
            if !project.root.join(include_dir).is_dir() {
                return Err(io::Error::other(format!(
                    "{include_dir}: expected an include directory"
                )));
            }
        }
        BuildKind::Executable { .. } => {}
        _ => cmake::check_library(&project.root, kind, permission, true)?,
    }

    if let Some(lockfile) = Lockfile::read(&project.root).map_err(io::Error::other)? {
        lockfile
            .check_manifest(&project.manifest)
            .map_err(|error| {
                io::Error::other(format!(
                    "depbolt.lock does not match the manifest: {error}; run update"
                ))
            })?;
    } else if !project.manifest.dependencies.is_empty() {
        return Err(io::Error::other("depbolt.lock is missing; run update"));
    }

    if project.manifest.dependencies.is_empty() && !project.manifest.adapters.is_empty() {
        return Err(io::Error::other(
            "adapters require packages in the dependency graph",
        ));
    }

    let source = project.root.join("src");

    if matches!(kind, BuildKind::Executable { .. })
        && !fs::symlink_metadata(&source).is_ok_and(|metadata| metadata.is_dir())
    {
        return Err(io::Error::other(format!(
            "{}: expected a source directory",
            source.display()
        )));
    }

    for path in &project.manifest.sources.active {
        let file = project.root.join(path);

        if !fs::symlink_metadata(&file).is_ok_and(|m| m.is_file())
            || file.canonicalize()? != source.canonicalize()?.join(&path["src/".len()..])
        {
            return Err(io::Error::other(format!(
                "{path}: expected a regular target source"
            )));
        }
    }

    let mut selected = Profile::resolve(&project.root, &project.manifest.profiles, name)?;
    let toolchain = Toolchain::detect_for(compiler)?;
    eprintln!(
        "C++ compiler: {} {} ({})",
        toolchain.compiler.path.display(),
        toolchain.compiler.version,
        toolchain.standard_library
    );

    eprintln!(
        "C compiler: {} {}",
        toolchain.c_compiler.path.display(),
        toolchain.c_compiler.version
    );

    let managed_directory = project.root.join(".depbolt");
    prepare_managed_directory(&managed_directory)?;
    let build = managed_directory.join("build");
    let comparisons = build.join("comparisons");
    ensure_directory(&build)?;

    let compiler_root = match toolchain.family {
        Compiler::Gcc => build,
        Compiler::Clang => {
            let directory = build.join("clang");
            ensure_directory(&directory)?;
            directory
        }
    };

    let profile = match name {
        "debug" | "release" => compiler_root.join(name),
        name => {
            let profiles = compiler_root.join("profiles");
            ensure_directory(&profiles)?;
            profiles.join(name)
        }
    };
    let configuration = profile.join("configure");
    let work = profile.join("work");

    for directory in [&profile, &configuration, &work] {
        ensure_directory(directory)?;
    }

    let scope = if purpose == BuildPurpose::Test {
        Scope::All
    } else {
        Scope::Production
    };
    let mut prepared = if project.manifest.dependencies.is_empty()
        || (scope == Scope::Production
            && project.manifest.dependencies.len() == project.manifest.dev_dependencies.len())
    {
        None
    } else {
        let cache_root = cache_root.ok_or_else(|| {
            io::Error::other("no absolute XDG_CACHE_HOME or HOME for the source cache")
        })?;

        let source_workspace = profile.join("sources");
        ensure_directory(&source_workspace)?;
        let locked =
            locked::build_sources(&project.root, cache_root, scope).map_err(io::Error::other)?;
        Some(sources::prepare(locked, &source_workspace)?)
    };

    let isolation = if prepared
        .as_ref()
        .is_some_and(sources::PreparedSources::has_zot)
    {
        Isolation::Bubblewrap
    } else {
        Isolation::Host
    };
    isolation.check(&toolchain)?;
    let isolated_work = match isolation {
        Isolation::Bubblewrap => Some(tempfile::tempdir_in(&profile)?),
        Isolation::Host => None,
    };
    let work = isolated_work
        .as_ref()
        .map_or(work.as_path(), |dir| dir.path());

    // The project lock serializes builds. A stable fresh directory keeps
    // generated metadata (e.g. pkg-config prefixes) identical between runs.
    // Never reuse a pre-existing directory after an interrupted build.
    let library_workspace = tempfile::Builder::new()
        .prefix("libraries-work")
        .rand_bytes(0)
        .tempdir_in(&profile)
        .or_else(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                tempfile::Builder::new()
                    .prefix("libraries-")
                    .tempdir_in(&profile)
            } else {
                Err(error)
            }
        })?;

    let mut identities = identity::Identities::new(&toolchain, name, &selected, isolation);
    let (inputs, test_inputs) = if let Some(prepared) = &mut prepared {
        prepared.apply_adapters(&project.manifest)?;
        let inputs = profile.join("inputs");
        ensure_directory(&inputs)?;
        let logs = profile.join("logs");
        ensure_directory(&logs)?;
        ensure_directory(&comparisons)?;
        dependencies::build_packages(
            prepared.packages(),
            &project.manifest,
            &toolchain,
            dependencies::Directories {
                project: &project.root,
                isolation,
                workspace: library_workspace.path(),
                inputs: &inputs,
                logs: &logs,
                comparisons: &comparisons,
                cache: cache_root.expect("prepared sources require a cache root"),
            },
            permission,
            &selected,
            &mut identities,
        )?
    } else {
        Default::default()
    };

    selected.cxxflags.append(&mut selected.project_warnings);
    let BuildKind::Executable { target } = kind else {
        let artifact = cmake::build_root_library(
            &project,
            &toolchain,
            &profile,
            library_workspace.path(),
            inputs,
            test_inputs,
            BuildOptions {
                profile: &selected,
                export,
                purpose,
            },
        )?;
        return Ok(BuiltProject {
            artifact,
            libraries: Vec::new(),
            lock,
        });
    };

    let id = identities.application(&project)?;
    let stamp = configuration.join("build-id");

    if !fs::symlink_metadata(&stamp).is_ok_and(|m| m.is_file()) || fs::read_to_string(&stamp)? != id
    {
        cmake::write_configuration(&stamp, &id)?;
    }

    let executable = cmake::build_executable(
        &toolchain,
        &project,
        target,
        &configuration,
        work,
        &inputs,
        BuildOptions {
            profile: &selected,
            export,
            purpose,
        },
    )?;

    if export {
        editor::export(&project.root, &profile, &inputs, &[work])?;
    }

    let (executable, libraries) = if purpose == BuildPurpose::Test {
        (executable, Vec::new())
    } else {
        let libraries = runtime::collect(work, &inputs)?;

        if isolation == Isolation::Bubblewrap {
            runtime::export(&profile, &executable, &libraries)?
        } else {
            (executable, libraries)
        }
    };

    identities.report(&project.manifest.name, &id);
    Ok(BuiltProject {
        artifact: executable,
        libraries,
        lock,
    })
}

/// Builds and installs an executable without replacing existing destination entries.
pub(crate) fn install_project(
    start: &Path,
    cache_root: Option<&Path>,
    permission: PackageBuildPermission,
    profile: &str,
    compiler: Compiler,
    prefix: &Path,
) -> io::Result<PathBuf> {
    let built = build_project_for(
        start,
        cache_root,
        permission,
        profile,
        compiler,
        BuildPurpose::Application,
        false,
    )?;
    runtime::install(&built, &start.join(prefix))
}

/// Removes the project's managed build directory under the project lock.
///
/// Returns the removed directory, or `None` if no build artifacts exist.
/// Rejects unowned managed directories and symbolic links at their roots.
/// Does not require the toolchain or alter the lockfile or source cache.
pub fn clean_project(start: &Path) -> io::Result<Option<PathBuf>> {
    let (project, _lock) = lock_project(start)?;
    let managed = project.root.join(".depbolt");

    match fs::symlink_metadata(&managed) {
        Ok(metadata) if metadata.is_dir() => {}

        Ok(_) => {
            return Err(io::Error::other(format!(
                "{}: expected a directory",
                managed.display()
            )));
        }

        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }

    if only_project_config(&managed)? {
        return Ok(None);
    }

    if !has_owner_marker(&managed)? {
        return Err(io::Error::other(format!(
            "{}: not a depbolt-owned build directory",
            managed.display()
        )));
    }

    let build = managed.join("build");

    match fs::symlink_metadata(&build) {
        Ok(metadata) if metadata.is_dir() => {}

        Ok(_) => {
            return Err(io::Error::other(format!(
                "{}: expected a directory",
                build.display()
            )));
        }

        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }

    fs::remove_dir_all(&build)
        .map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", build.display())))?;
    Ok(Some(build))
}

fn lock_project(start: &Path) -> io::Result<(Project, File)> {
    let root = project::find_project(start).map_err(io::Error::other)?.root;
    let lock = File::open(&root)?;
    lock.lock()?;
    let project = project::find_project(&root).map_err(io::Error::other)?;

    if project.root != root {
        return Err(io::Error::other(
            "project root changed while acquiring the project lock",
        ));
    }

    Ok((project, lock))
}

pub(crate) fn ensure_directory(path: &Path) -> io::Result<()> {
    match fs::create_dir(path) {
        Ok(()) => Ok(()),

        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            if fs::symlink_metadata(path)?.is_dir() {
                Ok(())
            } else {
                Err(io::Error::other(format!(
                    "{}: expected a directory",
                    path.display()
                )))
            }
        }

        Err(error) => Err(io::Error::new(
            error.kind(),
            format!("{}: {error}", path.display()),
        )),
    }
}

fn prepare_managed_directory(path: &Path) -> io::Result<()> {
    ensure_directory(path)?;
    let marker = path.join(".owner");

    if has_owner_marker(path)? {
        return Ok(());
    }

    if fs::read_dir(path)?.next().is_some() && !only_project_config(path)? {
        return Err(io::Error::other(format!(
            "{}: not a depbolt-owned build directory",
            path.display()
        )));
    }

    File::create_new(marker)?.write_all(OWNER.as_bytes())
}

fn only_project_config(path: &Path) -> io::Result<bool> {
    let mut entries = fs::read_dir(path)?;

    let Some(entry) = entries.next().transpose()? else {
        return Ok(false);
    };

    Ok(entry.file_name() == "config.toml"
        && entry.file_type()?.is_file()
        && entries.next().transpose()?.is_none())
}

fn has_owner_marker(path: &Path) -> io::Result<bool> {
    let marker = path.join(".owner");
    Ok(
        fs::symlink_metadata(&marker).is_ok_and(|metadata| metadata.is_file())
            && fs::read_to_string(&marker)? == OWNER,
    )
}

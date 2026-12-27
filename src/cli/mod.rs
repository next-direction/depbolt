use std::env;
use std::ffi::OsString;
use std::io::{self, Write};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

use crate::build;
use crate::build::toolchain::Compiler;
use crate::process::ProcessError;
use crate::project::lockfile::LockfileMode;
use crate::project::manifest::{Dependency, GitDependency, GitReference};
use crate::project::{self, UpdateSources};

use self::error::CliError;

mod credentials;
/// Diagnostics and exit-code mapping for the command line.
pub mod error;
mod registry;
mod tree;
mod workspace;

const CLI_NAME: &str = env!("CARGO_PKG_NAME");

/// Runs the command line using the current process arguments and prints to stdout or stderr.
pub fn run() -> ExitCode {
    match run_cli() {
        Ok(()) => ExitCode::SUCCESS,

        Err(error) => {
            eprintln!("Error: {error}");
            ExitCode::from(error.exit_code())
        }
    }
}

#[derive(Default)]
struct ResolutionFlags {
    locked: bool,
    offline: bool,
}

impl ResolutionFlags {
    fn accept(&mut self, flag: &std::ffi::OsStr) -> bool {
        match flag.to_str() {
            Some("--locked") if !self.locked => self.locked = true,
            Some("--offline") if !self.offline => self.offline = true,
            _ => return false,
        }

        true
    }
}

fn run_cli() -> Result<(), CliError> {
    let mut args = env::args_os().skip(1);
    let option = args.next();

    if let Some(command @ ("trust" | "search" | "info" | "publish" | "login" | "logout")) =
        option.as_deref().and_then(|s| s.to_str())
    {
        return registry::run(command, args);
    }

    if option
        .as_deref()
        .is_some_and(|option| option == "permissions")
    {
        let action = args.next().unwrap_or_default();
        let package = args.next();

        if let Some(extra) = args.next() {
            return Err(CliError::UnexpectedArgument(extra));
        }

        let name = package.as_deref().and_then(|n| n.to_str());

        match (action.to_str(), name) {
            (Some("list"), None) if package.is_none() => {}
            (Some("grant" | "revoke"), Some(name))
                if name
                    .parse::<crate::registry::QualifiedPackageName>()
                    .is_ok() => {}
            _ => {
                return Err(CliError::UnexpectedArgument(
                    "expected permissions list | grant <vendor/name> | revoke <vendor/name>".into(),
                ));
            }
        }

        return build::grants::manage(action.to_str().expect("validated action"), name)
            .map_err(CliError::Build);
    }

    if option.as_deref().is_some_and(|option| option == "cache") {
        let clean = match args.next().as_deref().and_then(|arg| arg.to_str()) {
            Some("stats") => false,
            Some("clean") => true,
            _ => return Err(CliError::InvalidCacheArguments),
        };

        if let Some(extra) = args.next() {
            return Err(CliError::UnexpectedArgument(extra));
        }

        return build::cache::manage(&source_cache_root()?, clean).map_err(CliError::Build);
    }

    if option.as_deref().is_some_and(|option| option == "new") {
        let name = args.next().ok_or(CliError::MissingProjectName)?;

        if let Some(extra) = args.next() {
            return Err(CliError::UnexpectedArgument(extra));
        }

        let root = project::create_project(&name).map_err(CliError::Project)?;
        println!("Created project {}", root.display());
        return Ok(());
    }

    if option.as_deref().is_some_and(|option| option == "init") {
        let name = args.next();

        if let Some(extra) = args.next() {
            return Err(CliError::UnexpectedArgument(extra));
        }

        let root = project::init_project(name.as_deref()).map_err(CliError::Project)?;
        println!("Initialized project in {}", root.display());
        return Ok(());
    }

    if option.as_deref().is_some_and(|option| option == "add") {
        return run_add(args);
    }

    if option.as_deref().is_some_and(|option| option == "remove") {
        let name = args.next().ok_or(CliError::MissingDependencyName)?;

        if let Some(extra) = args.next() {
            return Err(CliError::UnexpectedArgument(extra));
        }

        project::remove_dependency(&name).map_err(CliError::Project)?;
        println!("Removed dependency {}", name.to_string_lossy());
        return Ok(());
    }

    let run_application = option.as_deref().is_some_and(|option| option == "run");
    let test_application = option.as_deref().is_some_and(|option| option == "test");
    let install_application = option.as_deref().is_some_and(|option| option == "install");

    if run_application
        || test_application
        || install_application
        || option.as_deref().is_some_and(|option| option == "build")
    {
        let mut permission = build::PackageBuildPermission::Workspace;
        let mut profile = None;
        let mut compiler = None;
        let mut prefix = None;
        let mut export = false;

        // The build pipeline already enforces both guarantees for every profile.
        let mut flags = ResolutionFlags::default();

        while let Some(flag) = args.next() {
            if flags.accept(&flag) {
                continue;
            }

            match flag.to_str() {
                Some("--export-compile-commands")
                    if !export && !run_application && !install_application =>
                {
                    export = true;
                }
                Some("--allow-package-builds")
                    if permission == build::PackageBuildPermission::Workspace =>
                {
                    permission = build::PackageBuildPermission::Allow;
                }

                Some("--compiler") if compiler.is_none() => {
                    let name = args.next();
                    compiler = Some(match name.as_deref().and_then(|value| value.to_str()) {
                        Some("gcc") => Compiler::Gcc,
                        Some("clang") => Compiler::Clang,
                        _ => return Err(CliError::InvalidCompiler),
                    });
                }

                Some("--release") if profile.is_none() => {
                    profile = Some(String::from("release"));
                }

                Some("--profile") if profile.is_none() => {
                    let name = args
                        .next()
                        .and_then(|value| value.into_string().ok())
                        .filter(|value| project::manifest::valid_package_name(value))
                        .ok_or(CliError::InvalidProfile)?;
                    profile = Some(name);
                }

                Some("--prefix") if install_application && prefix.is_none() => {
                    let directory = args
                        .next()
                        .filter(|value| {
                            !value.is_empty() && !value.as_encoded_bytes().starts_with(b"-")
                        })
                        .ok_or(CliError::InvalidInstallArguments)?;
                    prefix = Some(PathBuf::from(directory));
                }

                Some("--") if run_application => break,
                _ => return Err(CliError::UnexpectedArgument(flag)),
            }
        }

        let profile = profile.as_deref().unwrap_or("debug");
        let compiler = compiler.unwrap_or_default();
        let start = env::current_dir().map_err(CliError::Build)?;
        let cache_root = source_cache_root().ok();

        if install_application {
            let prefix = prefix.ok_or(CliError::InvalidInstallArguments)?;
            let destination = build::install_project(
                &start,
                cache_root.as_deref(),
                permission,
                profile,
                compiler,
                &prefix,
            )
            .map_err(CliError::Build)?;
            println!("Installed {}", destination.display());
            return Ok(());
        }

        let build_project = |root: &std::path::Path| {
            build::build_project_locked(
                root,
                cache_root.as_deref(),
                permission,
                profile,
                compiler,
                run_application,
                export,
            )
            .map_err(CliError::Build)
        };

        if run_application {
            let (executable, _lock) = build_project(&start)?;
            io::stdout().flush().map_err(CliError::Build)?;
            io::stderr().flush().map_err(CliError::Build)?;
            let source = Command::new(&executable).args(args).exec();
            return Err(CliError::Tool(ProcessError::Io {
                program: executable.into_os_string(),
                source,
            }));
        }

        return workspace::run(&start, Some(profile), |root| {
            if test_application {
                return build::test_project_with_profile(
                    root,
                    cache_root.as_deref(),
                    permission,
                    profile,
                    compiler,
                    export,
                )
                .map_err(CliError::Build);
            }

            let (executable, _lock) = build_project(root)?;
            println!("Built {}", executable.display());
            Ok(())
        });
    }

    if option.as_deref().is_some_and(|option| option == "package") {
        let dry_run = match args.next() {
            None => false,
            Some(flag) if flag == "--dry-run" => true,
            Some(extra) => return Err(CliError::UnexpectedArgument(extra)),
        };

        if let Some(extra) = args.next() {
            return Err(CliError::UnexpectedArgument(extra));
        }

        let project = project::find_project(&env::current_dir().map_err(CliError::Build)?)
            .map_err(CliError::Project)?;
        return crate::registry::distribution::package(&project.root, dry_run)
            .map_err(CliError::Build);
    }

    if option.as_deref().is_some_and(|option| option == "fetch") {
        let mut access = project::LockedSourceAccess::AllowFetch;

        for arg in args {
            if arg != "--offline" || access == project::LockedSourceAccess::Offline {
                return Err(CliError::UnexpectedArgument(arg));
            }

            access = project::LockedSourceAccess::Offline;
        }

        let start = env::current_dir()
            .map_err(|error| CliError::Project(project::ProjectError::CurrentDirectory(error)))?;
        let sources = project::locked_sources(&start, &source_cache_root()?, access)
            .map_err(CliError::Fetch)?;
        println!("Verified {} locked sources", sources.len());
        return Ok(());
    }

    if option.as_deref().is_some_and(|option| option == "update") {
        return run_update(args);
    }

    if let Some(extra) = args.next() {
        return Err(CliError::UnexpectedArgument(extra));
    }

    if option.as_deref().is_some_and(|option| option == "clean") {
        let start = env::current_dir().map_err(CliError::Build)?;

        match build::clean_project(&start).map_err(CliError::Build)? {
            Some(path) => println!("Cleaned {}", path.display()),
            None => println!("No managed build artifacts to clean"),
        }

        return Ok(());
    }

    if option.as_deref().is_some_and(|option| option == "tree") {
        return tree::run().map_err(CliError::Tree);
    }

    if let Some(option) = option {
        if option == "--help" {
            println!(
                concat!(
                    "Usage: {name} [--help | --version]\n",
                    "       {name} new <name>\n",
                    "       {name} init [<name>]\n",
                    "       {name} add <name> --git <repository> (--tag | --branch | --commit) <reference>\n",
                    "       {name} permissions list | grant <vendor/name> | revoke <vendor/name>\n",
                    "       {name} add <vendor/name> --version <requirement> [--offline]\n",
                    "       {name} update --incremental --offline\n",
                    "       {name} add <name> --path <directory>\n",
                    "       {name} remove <name>\n",
                    "       {name} update [<name>] [--locked] [--offline]\n",
                    "       {name} trust keys\n",
                    "       {name} trust init <roots> | update | status [--registry <url>]\n",
                    "       {name} search <query> [--registry <url>]\n",
                    "       {name} login --username <user> --password-stdin [--registry <url>]\n",
                    "       {name} logout --username <user> [--registry <url>]\n",
                    "       {name} publish --username <user> [--signing-key <hex>] [--password-stdin] [--registry <url>]\n",
                    "       {name} info <vendor/package> [--registry <url>]\n",
                    "       {name} package [--dry-run]\n",
                    "       {name} fetch [--offline]\n",
                    "       {name} tree\n",
                    "       {name} build [--compiler <gcc|clang>] [--release | --profile <name>] [--allow-package-builds] [--export-compile-commands] [--locked] [--offline]\n",
                    "       {name} run [--compiler <gcc|clang>] [--release | --profile <name>] [--allow-package-builds] [--locked] [--offline] [-- <arguments>...]\n",
                    "       {name} test [--compiler <gcc|clang>] [--release | --profile <name>] [--allow-package-builds] [--export-compile-commands] [--locked] [--offline]\n",
                    "       {name} cache stats | cache clean\n",
                    "       {name} clean\n",
                    "       {name} install --prefix <directory> [--compiler <gcc|clang>] [--release | --profile <name>] [--allow-package-builds] [--locked] [--offline]\n\n",
                    "With no arguments, print the version.\n\n",
                    "In a directory with depbolt-workspace.toml, build, test and update run for each member.\n\n",
                    "Default registry: {registry}\n\n",
                    "Options:\n",
                    "  --help     Show this help\n",
                    "  --version  Print the version"
                ),
                name = CLI_NAME,
                registry = crate::registry::DEFAULT_REGISTRY,
            );
            return Ok(());
        }

        if option != "--version" {
            return Err(CliError::UnknownArgument(option));
        }
    }

    println!("{CLI_NAME} {}", env!("CARGO_PKG_VERSION"));
    Ok(())
}

fn run_update(args: impl Iterator<Item = OsString>) -> Result<(), CliError> {
    let mut flags = ResolutionFlags::default();
    let mut target = None;
    let mut incremental = false;

    for arg in args {
        if arg == "--incremental" && !incremental {
            incremental = true;
            continue;
        }

        if flags.accept(&arg) {
            continue;
        }

        if target.is_some()
            || !arg.to_str().is_some_and(|name| {
                project::manifest::valid_package_name(name)
                    || name
                        .parse::<crate::registry::QualifiedPackageName>()
                        .is_ok()
            })
        {
            return Err(CliError::UnexpectedArgument(arg));
        }

        target = arg.into_string().ok();
    }

    let start = env::current_dir()
        .map_err(|error| CliError::Project(project::ProjectError::CurrentDirectory(error)))?;
    let cache_root = source_cache_root()?;
    let sources = if flags.offline {
        UpdateSources::Offline
    } else {
        UpdateSources::LocalAndHttps
    };
    if incremental {
        if target.is_some() || flags.locked || !flags.offline {
            return Err(CliError::UnexpectedArgument(
                "--incremental (use update --incremental --offline)".into(),
            ));
        }

        return workspace::run(&start, None, |root| {
            let path = project::incremental(root, &cache_root).map_err(CliError::Update)?;
            println!("Updated lockfile {}", path.display());
            Ok(())
        });
    }

    let (mode, action) = if flags.locked {
        (LockfileMode::Verify, "Verified")
    } else {
        (LockfileMode::Write, "Updated")
    };

    workspace::run(&start, None, |root| {
        let path = project::update(root, &cache_root, target.as_deref(), sources, mode)
            .map_err(CliError::Update)?;
        println!("{action} lockfile {}", path.display());
        Ok(())
    })
}

fn source_cache_root() -> Result<PathBuf, CliError> {
    crate::sources::cache_root().ok_or(CliError::MissingCacheRoot)
}

fn run_add(args: impl Iterator<Item = OsString>) -> Result<(), CliError> {
    let mut args = args;
    let name = args.next().ok_or(CliError::InvalidAddArguments)?;
    let git_option = args.next().ok_or(CliError::InvalidAddArguments)?;
    let location = args.next().ok_or(CliError::InvalidAddArguments)?;

    if git_option == "--version" {
        let offline = match args.next() {
            None => false,
            Some(flag) if flag == "--offline" && args.next().is_none() => true,
            _ => return Err(CliError::InvalidAddArguments),
        };
        let version = project::VersionRequirement::parse(
            location.to_str().ok_or(CliError::InvalidAddArguments)?,
        )
        .map_err(|_| CliError::InvalidAddArguments)?;
        let cache = source_cache_root()?;
        let root = env::current_dir().map_err(CliError::Build)?;
        let request = Dependency::Registry {
            registry: crate::registry::DEFAULT_REGISTRY.into(),
            version,
        };
        let edit = project::manifest::add_with_backup(&name, request).map_err(CliError::Project)?;
        let result = if offline {
            project::incremental(&root, &cache)
        } else {
            project::update_lockfile(&root, &cache)
        };
        if let Err(error) = result {
            edit.rollback().map_err(CliError::Project)?;
            return Err(CliError::Update(error));
        }

        println!(
            "Added dependency {} {}",
            name.to_string_lossy(),
            location.to_string_lossy()
        );
        return Ok(());
    }

    if git_option == "--path" {
        if args.next().is_some() {
            return Err(CliError::InvalidAddArguments);
        }

        let path = location
            .into_string()
            .map_err(|_| CliError::InvalidAddArguments)?;
        project::add_dependency(&name, Dependency::Path(path)).map_err(CliError::Project)?;
        println!("Added dependency {}", name.to_string_lossy());
        return Ok(());
    }

    let [reference_option, reference] = args
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| CliError::InvalidAddArguments)?;

    if git_option != "--git" {
        return Err(CliError::InvalidAddArguments);
    }

    let git = location
        .into_string()
        .map_err(|_| CliError::InvalidAddArguments)?;
    let reference = reference
        .into_string()
        .map_err(|_| CliError::InvalidAddArguments)?;

    let reference = match reference_option.to_str() {
        Some("--tag") => GitReference::Tag(reference),
        Some("--branch") => GitReference::Branch(reference),
        Some("--commit") => GitReference::Commit(reference),
        _ => return Err(CliError::InvalidAddArguments),
    };

    project::add_dependency(&name, GitDependency { git, reference }).map_err(CliError::Project)?;
    println!("Added dependency {}", name.to_string_lossy());
    Ok(())
}

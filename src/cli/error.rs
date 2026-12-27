use crate::process::ProcessError;
use crate::project::{ProjectError, UpdateError};
use std::ffi::OsString;
use std::fmt;

/// A command-line usage or execution error that can be printed to stderr.
#[derive(Debug)]
pub enum CliError {
    UnknownArgument(OsString),
    UnexpectedArgument(OsString),
    MissingProjectName,
    InvalidAddArguments,
    MissingDependencyName,
    InvalidRegistryArguments,
    InvalidProfile,
    InvalidCompiler,
    InvalidCacheArguments,
    InvalidInstallArguments,
    Project(ProjectError),
    MissingCacheRoot,
    Update(UpdateError),
    Fetch(crate::project::LockedSourceError),
    Tool(ProcessError),
    Workspace(String),
    Registry(std::io::Error),
    Tree(std::io::Error),
    Build(std::io::Error),
}

impl CliError {
    /// Returns 2 for incorrect usage and 1 for execution failures.
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::UnknownArgument(_)
            | Self::UnexpectedArgument(_)
            | Self::MissingProjectName
            | Self::InvalidAddArguments
            | Self::MissingDependencyName
            | Self::InvalidRegistryArguments
            | Self::InvalidProfile
            | Self::InvalidCacheArguments
            | Self::InvalidCompiler
            | Self::InvalidInstallArguments
            | Self::Project(ProjectError::InvalidName(_)) => 2,
            Self::Tool(_)
            | Self::Project(_)
            | Self::MissingCacheRoot
            | Self::Fetch(_)
            | Self::Update(_)
            | Self::Workspace(_)
            | Self::Registry(_)
            | Self::Tree(_)
            | Self::Build(_) => 1,
        }
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownArgument(argument) => {
                write!(formatter, "unknown argument {argument:?}. See --help.")
            }

            Self::UnexpectedArgument(argument) => {
                write!(
                    formatter,
                    "unexpected extra argument {argument:?}. See --help."
                )
            }

            Self::Fetch(error) => fmt::Display::fmt(error, formatter),
            Self::Workspace(message) => formatter.write_str(message),
            Self::Tool(error) => fmt::Display::fmt(error, formatter),
            Self::Registry(error) | Self::Tree(error) | Self::Build(error) => fmt::Display::fmt(error, formatter),

            Self::MissingProjectName => {
                write!(formatter, "expected a project name after new. See --help.")
            }

            Self::InvalidAddArguments => write!(
                formatter,
                "expected add <name> --git <repository> (--tag | --branch | --commit) \
                <reference>, add <vendor/name> --version <requirement> [--offline] or add <name> --path <directory>. See --help."
            ),

            Self::InvalidRegistryArguments => formatter.write_str("invalid registry arguments. See --help."),
            Self::InvalidProfile => formatter.write_str("expected --profile <name>. See --help."),
            Self::InvalidCacheArguments => formatter.write_str("expected cache stats or cache clean. See --help."),
            Self::InvalidCompiler => formatter.write_str("expected --compiler gcc or --compiler clang. See --help."),

            Self::InvalidInstallArguments => write!(
                formatter,
                "expected install --prefix <directory> [--compiler <gcc|clang>] [--release | --profile <name>] [--allow-package-builds]. See --help."
            ),

            Self::MissingDependencyName => {
                write!(
                    formatter,
                    "expected a dependency name after remove. See --help."
                )
            }

            Self::Project(error) => fmt::Display::fmt(error, formatter),
            Self::MissingCacheRoot => formatter.write_str(
                "could not determine the source cache directory; set XDG_CACHE_HOME or HOME to an absolute path",
            ),
            Self::Update(error) => fmt::Display::fmt(error, formatter),
        }
    }
}

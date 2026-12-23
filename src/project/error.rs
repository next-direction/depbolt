use std::error::Error;
use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::PathBuf;

use super::manifest::{MANIFEST_FILE_NAME, ManifestError};

/// A failure to locate, initialize, or modify a project.
#[derive(Debug)]
pub enum ProjectError {
    InvalidName(OsString),
    CurrentDirectory(io::Error),
    Conflict {
        path: PathBuf,
        expected: &'static str,
    },
    Create {
        path: PathBuf,
        source: io::Error,
    },
    Inspect {
        path: PathBuf,
        source: io::Error,
    },
    NotFound {
        start: PathBuf,
    },
    Manifest(ManifestError),
    DependencyExists {
        path: PathBuf,
        name: String,
    },
    DependencyNotFound {
        path: PathBuf,
        name: String,
    },
    Edit {
        path: PathBuf,
        reason: String,
    },
    Update {
        path: PathBuf,
        source: io::Error,
    },
}

impl Error for ProjectError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::CurrentDirectory(error)
            | Self::Create { source: error, .. }
            | Self::Inspect { source: error, .. }
            | Self::Update { source: error, .. } => Some(error),
            Self::Manifest(error) => Some(error),
            _ => None,
        }
    }
}

impl fmt::Display for ProjectError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName(name) => write!(
                formatter,
                "invalid project name {name:?}. Start with an ASCII lowercase letter and use \
                only lowercase letters, digits and single hyphens between parts."
            ),
            Self::Create { path, source } => {
                write!(formatter, "could not create {}: {source}", path.display())
            }
            Self::CurrentDirectory(error) => {
                write!(
                    formatter,
                    "could not determine the current directory: {error}"
                )
            }
            Self::Conflict { path, expected } => {
                write!(
                    formatter,
                    "could not use {}: expected {expected}",
                    path.display()
                )
            }
            Self::Inspect { path, source } => {
                write!(formatter, "could not inspect {}: {source}", path.display())
            }
            Self::NotFound { start } => write!(
                formatter,
                "no {MANIFEST_FILE_NAME} found in {} or its parent directories",
                start.display()
            ),
            Self::Manifest(error) => fmt::Display::fmt(error, formatter),
            Self::DependencyExists { path, name } => {
                write!(
                    formatter,
                    "{}: dependency {name:?} already exists",
                    path.display()
                )
            }
            Self::DependencyNotFound { path, name } => {
                write!(
                    formatter,
                    "{}: dependency {name:?} not found",
                    path.display()
                )
            }
            Self::Edit { path, reason } => {
                write!(formatter, "could not edit {}: {reason}", path.display())
            }
            Self::Update { path, source } => {
                write!(formatter, "could not update {}: {source}", path.display())
            }
        }
    }
}

use std::error::Error;
use std::fmt;
use std::io;
use std::path::PathBuf;

use crate::project::manifest::ManifestError;
use crate::toml_fields::FieldError;

/// A file access, syntax, field validation, or manifest consistency error for `depbolt.lock`.
#[derive(Debug)]
pub struct LockfileError {
    pub(super) path: PathBuf,
    pub(super) problem: LockfileProblem,
}

#[derive(Debug)]
pub(super) enum LockfileProblem {
    NotRegularFile,
    WouldChange,
    Read(io::Error),
    Write(io::Error),
    Manifest(Box<ManifestError>),
    ManifestChanged(LockfileMismatch),
    Syntax(toml::de::Error),
    Field(FieldError),
}

impl From<FieldError> for LockfileProblem {
    fn from(error: FieldError) -> Self {
        Self::Field(error)
    }
}

impl fmt::Display for LockfileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: ", self.path.display())?;
        match &self.problem {
            LockfileProblem::WouldChange => {
                formatter.write_str("update would change the lockfile with --locked")
            }
            LockfileProblem::NotRegularFile => formatter.write_str("expected a regular lockfile"),
            LockfileProblem::Read(error) => write!(formatter, "could not read lockfile: {error}"),
            LockfileProblem::Write(error) => write!(formatter, "could not write lockfile: {error}"),
            LockfileProblem::Manifest(error) => write!(formatter, "{error}"),
            LockfileProblem::ManifestChanged(error) => {
                write!(
                    formatter,
                    "resolution does not match the current manifest: {error}"
                )
            }
            LockfileProblem::Syntax(error) => write!(formatter, "{error}"),
            LockfileProblem::Field(error) => write!(formatter, "{error}"),
        }
    }
}

impl Error for LockfileError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match &self.problem {
            LockfileProblem::Read(error) | LockfileProblem::Write(error) => Some(error),
            LockfileProblem::Manifest(error) => Some(error.as_ref()),
            LockfileProblem::ManifestChanged(error) => Some(error),
            LockfileProblem::Syntax(error) => Some(error),
            _ => None,
        }
    }
}

/// A difference between a valid lockfile and the manifest's current Git requirements.
#[derive(Debug)]
pub struct LockfileMismatch {
    pub(super) dependency: String,
    pub(super) reason: &'static str,
}

impl fmt::Display for LockfileMismatch {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "dependency {:?}: {}",
            self.dependency, self.reason
        )
    }
}

impl Error for LockfileMismatch {}

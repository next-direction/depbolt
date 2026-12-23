use std::error::Error;
use std::fmt;
use std::path::Path;
use std::process::Command;

use crate::process::{self, ProcessError};
use crate::project::manifest::{self, GitReference};

/// Shared cache for local Git sources.
pub mod cache;
pub(crate) mod package_manifest;
pub(crate) mod snapshot;
pub(crate) mod source;

pub use package_manifest::{PackageManifestError, read_package_manifest};

/// A failed Git resolution, with the dependency, reference and repository in the diagnostic.
#[derive(Debug)]
pub struct GitResolutionError {
    context: String,
    problem: ResolutionProblem,
}

#[derive(Debug)]
enum ResolutionProblem {
    Git(ProcessError),
    ExpectedCommit,
    InvalidGitOutput,
}

impl fmt::Display for GitResolutionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.context, self.problem)
    }
}

impl fmt::Display for ResolutionProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResolutionProblem::Git(error) => {
                write!(formatter, "{error}")?;

                if let ProcessError::Unsuccessful { output, .. } = error {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    let reason = stderr.trim();

                    if !reason.is_empty() {
                        write!(formatter, ": {reason}")?;
                    }
                }

                Ok(())
            }

            ResolutionProblem::ExpectedCommit => {
                formatter.write_str("expected the full object ID of a commit")
            }

            ResolutionProblem::InvalidGitOutput => {
                formatter.write_str("Git did not return a full object ID")
            }
        }
    }
}

impl Error for GitResolutionError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.problem)
    }
}

impl Error for ResolutionProblem {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            ResolutionProblem::Git(error) => Some(error),
            _ => None,
        }
    }
}

/// Resolves a direct dependency to a full commit ID in a local worktree or bare repository.
///
/// Runs Git without fetching objects or modifying the repository. Returns an error when Git
/// cannot read the repository, the reference is invalid or absent, or it does not identify a
/// commit. An explicit commit ID must identify the commit object itself.
pub fn resolve_commit(
    repository: &Path,
    dependency_name: &str,
    reference: &GitReference,
) -> Result<String, GitResolutionError> {
    resolve_reference(repository, reference).map_err(|problem| GitResolutionError {
        context: format!(
            "could not resolve dependency {dependency_name:?} at {reference:?} in {}",
            repository.display()
        ),
        problem,
    })
}

fn resolve_reference(
    repository: &Path,
    reference: &GitReference,
) -> Result<String, ResolutionProblem> {
    let object = if let Some(name) = ref_name(reference) {
        read_ref(repository, &name)?
    } else if let GitReference::Commit(id) = reference
        && manifest::is_full_git_id(id)
    {
        id.to_ascii_lowercase()
    } else {
        return Err(ResolutionProblem::ExpectedCommit);
    };

    let revision = format!("{object}^{{commit}}");
    let commit = git_object_id(
        repository,
        &["rev-parse", "--verify", "--end-of-options", &revision],
    )?;

    if matches!(reference, GitReference::Tag(_)) || commit == object {
        Ok(commit)
    } else {
        Err(ResolutionProblem::ExpectedCommit)
    }
}

fn ref_name(reference: &GitReference) -> Option<String> {
    match reference {
        GitReference::Tag(name) => Some(format!("refs/tags/{name}")),
        GitReference::Branch(name) => Some(format!("refs/heads/{name}")),
        GitReference::Commit(_) => None,
    }
}

fn read_ref(repository: &Path, name: &str) -> Result<String, ResolutionProblem> {
    git_object_id(repository, &["show-ref", "--verify", "--hash", "--", name])
}

fn repository_command(repository: &Path) -> Command {
    let git_dir = if repository.join(".git").exists() {
        "--git-dir=.git"
    } else {
        "--git-dir=."
    };

    let mut command = git_command();
    command.arg("-C").arg(repository).arg(git_dir);
    command
}

fn git_object_id(repository: &Path, args: &[&str]) -> Result<String, ResolutionProblem> {
    let output =
        process::run(repository_command(repository).args(args)).map_err(ResolutionProblem::Git)?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let id = stdout.trim();

    if manifest::is_full_git_id(id) {
        Ok(id.to_owned())
    } else {
        Err(ResolutionProblem::InvalidGitOutput)
    }
}

fn git_command() -> Command {
    let mut command = Command::new("git");
    command
        .arg("--no-replace-objects")
        .args(["-c", "core.hooksPath=/dev/null"])
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env_remove("GIT_CONFIG_COUNT")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .env_remove("GIT_NAMESPACE");
    command
}

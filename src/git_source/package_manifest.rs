use std::error::Error;
use std::fmt;
use std::io;
use std::path::Path;

use crate::process;
use crate::project::manifest::{self, Dependency, GitReference, MANIFEST_FILE_NAME, Manifest};

use super::{ResolutionProblem, repository_command, resolve_reference};

/// Failure to read or validate package metadata at a selected commit.
#[derive(Debug)]
pub struct PackageManifestError {
    context: String,
    problem: io::Error,
}

impl fmt::Display for PackageManifestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.context, self.problem)
    }
}

impl Error for PackageManifestError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.problem)
    }
}

/// Reads the root manifest from the exact selected commit of a Git repository.
///
/// Returns `None` if the commit has no manifest. A present entry must be a regular file
/// containing a valid manifest with the requested package name and only exact commit
/// requirements. Invalid commits, Git failures, and invalid manifests return errors.
/// The repository and working tree are unchanged. Source locations must be validated by
/// the resolver against the package's original source before acquiring its dependencies.
pub fn read_package_manifest(
    repository: &Path,
    dependency_name: &str,
    commit: &str,
) -> Result<Option<Manifest>, PackageManifestError> {
    read_manifest(repository, dependency_name, commit, None)
}

pub(crate) fn read_manifest(
    repository: &Path,
    dependency_name: &str,
    commit: &str,
    pin: Option<(&crate::registry::RegistryPin, &manifest::features::Plan)>,
) -> Result<Option<Manifest>, PackageManifestError> {
    read_checked(repository, dependency_name, commit, pin).map_err(|problem| PackageManifestError {
        context: format!(
            "dependency {dependency_name:?}, commit {commit}, {}",
            repository.display()
        ),
        problem,
    })
}

fn read_checked(
    repository: &Path,
    dependency_name: &str,
    commit: &str,
    pin: Option<(&crate::registry::RegistryPin, &manifest::features::Plan)>,
) -> io::Result<Option<Manifest>> {
    let commit = resolve_reference(repository, &GitReference::Commit(commit.to_owned()))
        .map_err(io::Error::other)?;
    let entry = process::run(repository_command(repository).args([
        "ls-tree",
        "--format=%(objectmode) %(objecttype) %(objectname)",
        &commit,
        "--",
        MANIFEST_FILE_NAME,
    ]))
    .map_err(|error| io::Error::other(ResolutionProblem::Git(error)))?;
    if entry.stdout.is_empty() {
        return Ok(None);
    }

    let entry = std::str::from_utf8(&entry.stdout).map_err(io::Error::other)?;
    let fields: Vec<_> = entry.split_whitespace().collect();
    let ["100644" | "100755", "blob", object] = fields.as_slice() else {
        return Err(invalid("depbolt.toml must be a regular file in the commit"));
    };
    if !manifest::is_full_git_id(object) {
        return Err(invalid("Git did not return a full manifest object ID"));
    }

    let content = process::run(repository_command(repository).args(["cat-file", "blob", object]))
        .map_err(|error| io::Error::other(ResolutionProblem::Git(error)))?;
    let input = std::str::from_utf8(&content.stdout)
        .map_err(|error| invalid(format!("depbolt.toml must be UTF-8: {error}")))?;
    let path = Path::new(MANIFEST_FILE_NAME);
    let manifest = Manifest::parse_at(path, input).map_err(io::Error::other)?;

    if !manifest.adapters.is_empty() {
        return Err(io::Error::other(
            "adapters are only supported in the root manifest",
        ));
    }

    if manifest.name != dependency_name {
        return Err(invalid(format!(
            "depbolt.toml: package.name {:?} does not match the requested name {dependency_name:?}",
            manifest.name
        )));
    }
    if let Some((pin, plan)) = pin {
        if manifest.version != pin.version {
            return Err(invalid(format!(
                "package.version {} does not match registry version {}",
                manifest.version, pin.version
            )));
        }

        let (_, inactive) = manifest.features.select(manifest::features::Request {
            names: plan.names.clone(),
            defaults: false,
            ..Default::default()
        })?;

        if manifest.dependencies.len() != pin.requirements.len() + inactive.len()
            || manifest.dependencies.iter().any(|(name, request)| {
                let Dependency::Registry { version, .. } = request else {
                    return true;
                };

                !inactive.contains(name) && pin.requirements.get(name) != Some(version)
            })
        {
            return Err(invalid(
                "package dependencies differ from registry requirements",
            ));
        }

        return Ok(Some(manifest));
    }

    for (name, request) in &manifest.dependencies {
        if matches!(request, Dependency::Path(_)) {
            return Err(invalid(format!(
                "depbolt.toml: dependencies.{name}: a Git package may not require a path dependency"
            )));
        }
        if !matches!(request, Dependency::Git(request) if matches!(request.reference, GitReference::Commit(_)))
        {
            return Err(invalid(format!(
                "depbolt.toml: dependencies.{name}: expected an exact commit requirement"
            )));
        }
    }
    Ok(Some(manifest))
}

fn invalid(reason: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.into())
}

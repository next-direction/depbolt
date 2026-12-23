use std::env;
use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::fs::OpenOptions;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::source::GitSource;
use super::{ResolutionProblem, git_command, ref_name, resolve_reference};
use crate::process;
use crate::project::manifest::{self, GitReference};

/// Whether a missing commit may be obtained from the local source repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Acquisition {
    Offline,
    AllowLocal,
}

/// Whether a missing commit may be obtained over HTTPS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpsAcquisition {
    Offline,
    AllowHttps,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fetch {
    Offline,
    Allowed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RepositoryState {
    Existing,
    Cloned,
}

/// A failed cache request, with the source and requested revision in the diagnostic.
#[derive(Debug)]
pub struct GitCacheError {
    location: OsString,
    revision: String,
    problem: io::Error,
}

impl fmt::Display for GitCacheError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "could not cache {} from {}: {}",
            self.revision,
            self.location.to_string_lossy(),
            self.problem
        )
    }
}

impl Error for GitCacheError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.problem)
    }
}

/// Ensures a full commit ID is available in a shared bare repository and returns its path.
///
/// Only trusted local Git repositories are supported. The exact absolute source path is the
/// identity; callers that want to share a cache entry must pass the same path spelling. The
/// source is not accessed on a hit or in offline mode. The cache must be writable: the request
/// locks the entry and protects the commit from Git's garbage collection with an internal ref.
///
/// Returns an error for an invalid path or ID, a cache or Git failure, or an unavailable commit.
/// A failed initial acquisition does not publish a bare repository.
pub fn ensure_local_commit(
    cache_root: &Path,
    source: &Path,
    commit: &str,
    acquisition: Acquisition,
) -> Result<PathBuf, GitCacheError> {
    if !source.is_absolute() {
        return Err(cache_error(
            source.as_os_str(),
            commit,
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected an absolute source path",
            ),
        ));
    }
    ensure_commit(
        cache_root,
        &GitSource::Local(source.into()),
        commit,
        match acquisition {
            Acquisition::Offline => Fetch::Offline,
            Acquisition::AllowLocal => Fetch::Allowed,
        },
    )
    .map_err(|problem| cache_error(source.as_os_str(), commit, problem))
}

/// Ensures an exact commit from a public HTTPS repository is in the shared bare cache.
///
/// Cache hits and offline requests do not contact the server. An allowed miss uses Git with
/// certificate verification and without redirects or credentials. `GIT_SSL_CAINFO`, if set,
/// selects a certificate bundle. The cache must be writable to lock the entry and pin the commit.
/// Returns an error for an invalid URL or ID, an unavailable commit, or a cache or Git failure.
pub fn ensure_https_commit(
    cache_root: &Path,
    url: &str,
    commit: &str,
    acquisition: HttpsAcquisition,
) -> Result<PathBuf, GitCacheError> {
    let source = GitSource::parse_https(url)
        .map_err(|problem| cache_error(OsStr::new("<invalid HTTPS URL>"), commit, problem))?;
    ensure_commit(
        cache_root,
        &source,
        commit,
        match acquisition {
            HttpsAcquisition::Offline => Fetch::Offline,
            HttpsAcquisition::AllowHttps => Fetch::Allowed,
        },
    )
    .map_err(|problem| cache_error(OsStr::new(url), commit, problem))
}

fn cache_error(location: &OsStr, commit: &str, problem: io::Error) -> GitCacheError {
    GitCacheError {
        location: location.to_owned(),
        revision: format!("commit {commit}"),
        problem,
    }
}

/// Resolves an HTTPS requirement for an explicit update and pins the resulting commit.
pub(crate) fn resolve_https_commit(
    cache_root: &Path,
    url: &str,
    reference: &GitReference,
    acquisition: HttpsAcquisition,
) -> Result<(PathBuf, String), GitCacheError> {
    if let GitReference::Commit(id) = reference {
        let repository = ensure_https_commit(cache_root, url, id, acquisition)?;
        return Ok((repository, id.to_ascii_lowercase()));
    }

    let error = |location: &str, problem| GitCacheError {
        location: location.into(),
        revision: format!("{reference:?}"),
        problem,
    };
    let source =
        GitSource::parse_https(url).map_err(|problem| error("<invalid HTTPS URL>", problem))?;
    let name = ref_name(reference).expect("tags and branches have a Git ref name");
    process::run(git_command().args(["check-ref-format", &name]))
        .map_err(|problem| error(url, git_error(problem)))?;

    let fetch = match acquisition {
        HttpsAcquisition::Offline => Fetch::Offline,
        HttpsAcquisition::AllowHttps => Fetch::Allowed,
    };

    with_repository(cache_root, &source, fetch, |repository, state| {
        if fetch == Fetch::Allowed && state == RepositoryState::Existing {
            // Replace this exact cached ref even if the remote tag or branch moved backwards.
            fetch_revision(repository, &source, &format!("+{name}:{name}"))?;
        }
        let commit = resolve_reference(repository, reference).map_err(io::Error::other)?;
        pin_commit(repository, &commit)?;
        Ok(commit)
    })
    .map_err(|problem| error(url, problem))
}

fn ensure_commit(
    cache_root: &Path,
    source: &GitSource<'_>,
    commit: &str,
    fetch: Fetch,
) -> io::Result<PathBuf> {
    if !manifest::is_full_git_id(commit) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a full Git commit ID",
        ));
    }

    let commit = commit.to_ascii_lowercase();
    with_repository(cache_root, source, fetch, |repository, _| {
        prepare_commit(repository, source, &commit, fetch)
    })
    .map(|(repository, ())| repository)
}

fn with_repository<T>(
    cache_root: &Path,
    source: &GitSource<'_>,
    fetch: Fetch,
    prepare: impl FnOnce(&Path, RepositoryState) -> io::Result<T>,
) -> io::Result<(PathBuf, T)> {
    let entry = source.cache_entry(cache_root);
    let repository = entry.join("source.git");

    if fetch == Fetch::Allowed {
        fs::create_dir_all(&entry)?;
    } else if !entry.try_exists()? {
        return Err(offline_entry_missing());
    }

    // Keep the lock file in place: all waiting processes must lock the same inode.
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(entry.join("lock"))?;
    lock.lock()?;

    let result = if repository.try_exists()? {
        prepare(&repository, RepositoryState::Existing)?
    } else if fetch == Fetch::Allowed {
        let temporary = tempfile::tempdir_in(&entry)?;
        let staged = temporary.path().join("source.git");
        run_transport(source, |command, location| {
            command
                .args([
                    "clone",
                    "--quiet",
                    "--bare",
                    "--no-local",
                    "--template=",
                    "--",
                ])
                .arg(location)
                .arg(&staged);
        })?;
        let result = prepare(&staged, RepositoryState::Cloned)?;
        fs::rename(&staged, &repository)?;
        result
    } else {
        return Err(offline_entry_missing());
    };

    Ok((repository, result))
}

fn offline_entry_missing() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "no cache entry in offline mode")
}

fn prepare_commit(
    repository: &Path,
    source: &GitSource<'_>,
    commit: &str,
    fetch: Fetch,
) -> io::Result<()> {
    let reference = GitReference::Commit(commit.to_owned());
    match resolve_reference(repository, &reference) {
        Ok(_) => {}
        Err(problem) if fetch == Fetch::Offline => {
            return Err(io::Error::other(format!(
                "commit unavailable in offline mode: {problem}"
            )));
        }
        Err(_) => {
            fetch_revision(repository, source, commit)?;
            resolve_reference(repository, &reference).map_err(io::Error::other)?;
        }
    }
    pin_commit(repository, commit)
}

fn fetch_revision(repository: &Path, source: &GitSource<'_>, revision: &str) -> io::Result<()> {
    run_transport(source, |command, location| {
        command
            .arg("-C")
            .arg(repository)
            .args([
                "--git-dir=.",
                "fetch",
                "--no-tags",
                "--no-recurse-submodules",
                "--no-auto-maintenance",
                "--no-write-fetch-head",
                "--",
            ])
            .arg(location)
            .arg(revision);
    })
}

fn pin_commit(repository: &Path, commit: &str) -> io::Result<()> {
    let pin = format!("refs/depbolt/commits/{commit}");
    process::run(git_command().arg("-C").arg(repository).args([
        "--git-dir=.",
        "update-ref",
        "--no-deref",
        &pin,
        commit,
    ]))
    .map_err(git_error)?;
    Ok(())
}

fn run_transport(
    source: &GitSource<'_>,
    args: impl FnOnce(&mut Command, &OsStr),
) -> io::Result<()> {
    let mut command = git_command();
    let https_home;
    let https_location;
    let location = match source {
        GitSource::Local(path) => {
            command.env("GIT_ALLOW_PROTOCOL", "file");
            path.as_os_str()
        }
        GitSource::Https(url) => {
            // libcurl can read .netrc even when Git's credential helpers are disabled.
            https_home = tempfile::tempdir()?;
            command
                .env_clear()
                .env("HOME", https_home.path())
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_ALLOW_PROTOCOL", "https")
                .env("GIT_TERMINAL_PROMPT", "0")
                .env("GIT_ASKPASS", "/bin/false")
                .arg("--git-dir")
                .arg(https_home.path().join("unused.git"))
                .args([
                    "-c",
                    "http.sslVerify=true",
                    "-c",
                    "http.followRedirects=false",
                    "-c",
                    "credential.helper=",
                ]);
            for key in ["PATH", "GIT_SSL_CAINFO"] {
                if let Some(value) = env::var_os(key) {
                    command.env(key, value);
                }
            }
            // Git selects the transport case-sensitively. Keep the original URL in the key.
            let (_, rest) = url.split_once("://").expect("HTTPS sources have a scheme");
            https_location = format!("https://{rest}");
            OsStr::new(&https_location)
        }
    };
    args(&mut command, location);
    process::run(&mut command).map_err(git_error)?;
    Ok(())
}

fn git_error(error: process::ProcessError) -> io::Error {
    io::Error::other(ResolutionProblem::Git(error))
}

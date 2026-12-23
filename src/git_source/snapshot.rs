use std::ffi::OsStr;
use std::fs::{self, File};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use crate::process;
use crate::project::manifest::{self, GitReference};

use super::{ResolutionProblem, repository_command, resolve_reference};

struct TreeEntry<'a> {
    mode: &'a str,
    object: &'a str,
    path: PathBuf,
}

/// Copies the tracked files of an exact commit into a new directory.
/// The caller owns the directory and is responsible for cleanup on failure.
pub(crate) fn materialize_commit(
    repository: &Path,
    commit: &str,
    destination: &Path,
) -> io::Result<()> {
    let commit = resolve_reference(repository, &GitReference::Commit(commit.to_owned()))
        .map_err(io::Error::other)?;
    let tree = process::run(repository_command(repository).args([
        "ls-tree",
        "-r",
        "-z",
        "--full-tree",
        &commit,
    ]))
    .map_err(|error| io::Error::other(ResolutionProblem::Git(error)))?;

    let mut entries = Vec::new();

    if !tree.stdout.is_empty() {
        let records = tree.stdout.strip_suffix(&[0]).ok_or_else(invalid_entry)?;
        entries = records
            .split(|byte| *byte == 0)
            .map(parse_entry)
            .collect::<io::Result<Vec<_>>>()?;
    }

    fs::create_dir(destination)?;

    for entry in &entries {
        let parent = entry
            .path
            .parent()
            .expect("validated relative tree path has a parent");
        fs::create_dir_all(destination.join(parent))?;
    }

    for entry in entries {
        let path = destination.join(&entry.path);
        let mut command = repository_command(repository);
        command.args(["cat-file", "blob", entry.object]);

        if entry.mode != "120000" {
            let file = File::create_new(&path)?;
            let mode = if entry.mode == "100755" { 0o755 } else { 0o644 };
            file.set_permissions(fs::Permissions::from_mode(mode))?;
            command.stdout(file);
        }

        let content = process::run(&mut command)
            .map_err(|error| io::Error::other(ResolutionProblem::Git(error)))?;

        if entry.mode == "120000" {
            symlink(OsStr::from_bytes(&content.stdout), &path)?;
        }
    }

    Ok(())
}

fn parse_entry(record: &[u8]) -> io::Result<TreeEntry<'_>> {
    let mut fields = record.splitn(2, |byte| *byte == b'\t');
    let header = fields.next().ok_or_else(invalid_entry)?;
    let path = fields.next().ok_or_else(invalid_entry)?;
    let header = std::str::from_utf8(header).map_err(|_| invalid_entry())?;
    let fields = header.split_whitespace().collect::<Vec<_>>();

    let [mode, kind, object] = fields.as_slice() else {
        return Err(invalid_entry());
    };

    if path.split(|byte| *byte == b'/').any(|part| {
        part.is_empty() || part == b"." || part == b".." || part.eq_ignore_ascii_case(b".git")
    }) {
        return Err(io::Error::other("invalid path in Git tree"));
    }

    if *mode == "160000" {
        return Err(io::Error::other(format!(
            "Git submodule {:?} is not supported in build sources",
            OsStr::from_bytes(path)
        )));
    }

    if !matches!(*mode, "100644" | "100755" | "120000")
        || *kind != "blob"
        || !manifest::is_full_git_id(object)
    {
        return Err(invalid_entry());
    }

    Ok(TreeEntry {
        mode,
        object,
        path: PathBuf::from(OsStr::from_bytes(path)),
    })
}

fn invalid_entry() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid Git tree entry")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_tree_paths_that_could_escape_or_change_git_metadata() {
        let object = "a".repeat(40);

        for path in [
            "/outside",
            "../outside",
            "dir/../outside",
            "dir//file",
            "dir/.git/config",
        ] {
            let record = format!("100644 blob {object}\t{path}");
            assert!(parse_entry(record.as_bytes()).is_err(), "{path}");
        }
    }
}

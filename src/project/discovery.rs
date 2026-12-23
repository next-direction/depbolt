use std::fs;
use std::io;
use std::path::Path;

use super::manifest::{MANIFEST_FILE_NAME, Manifest};
use super::{Project, ProjectError};

/// Searches the starting directory and its ancestors for a project manifest.
///
/// Stops at the nearest manifest and reports an error if it is invalid.
pub fn find_project(start: &Path) -> Result<Project, ProjectError> {
    let start = fs::canonicalize(start).map_err(|source| super::inspect_error(start, source))?;
    let metadata = fs::metadata(&start).map_err(|source| super::inspect_error(&start, source))?;

    if !metadata.is_dir() {
        return Err(ProjectError::Conflict {
            path: start,
            expected: "a directory",
        });
    }

    for directory in start.ancestors() {
        let path = directory.join(MANIFEST_FILE_NAME);

        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() => {
                let manifest = Manifest::read_root(directory).map_err(ProjectError::Manifest)?;
                return Ok(Project {
                    root: directory.to_owned(),
                    manifest,
                });
            }
            Ok(_) => {
                return Err(ProjectError::Conflict {
                    path,
                    expected: "a regular manifest file",
                });
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(source) => return Err(super::inspect_error(&path, source)),
        }
    }

    Err(ProjectError::NotFound { start })
}

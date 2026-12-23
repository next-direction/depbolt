use std::collections::BTreeSet;
use std::io;
use std::path::Path;

use toml::Value;

use super::CliError;
use crate::project::manifest::{MANIFEST_FILE_NAME, Manifest};
use crate::project::profile::{self, Profile};
use crate::project::workspace::{self, FILE};
use crate::toml_fields::{self, FieldError};

pub(super) fn run(
    start: &Path,
    selected: Option<&str>,
    command: impl Fn(&Path) -> Result<(), CliError>,
) -> Result<(), CliError> {
    let path = start.join(FILE);

    match path.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return command(start),
        Err(error) => return Err(CliError::Workspace(format!("{FILE}: {error}"))),
        Ok(metadata) if !metadata.is_file() => {
            return Err(CliError::Workspace(format!(
                "{FILE}: expected a regular file"
            )));
        }
        Ok(_) => {}
    }

    let members = read_members(start, selected)
        .map_err(|error| CliError::Workspace(format!("{}: {error}", path.display())))?;

    for member in members {
        // An earlier build may have changed a later member's directory.
        check_path(start, &member)
            .map_err(|error| CliError::Workspace(format!("{member}: {error}")))?;
        println!("==> {member}");
        command(&start.join(&member))
            .map_err(|error| CliError::Workspace(format!("{member}: {error}")))?;
    }

    Ok(())
}

fn read_members(root: &Path, selected: Option<&str>) -> Result<Vec<String>, FieldError> {
    let invalid = |error: io::Error| FieldError::new(FILE, error.to_string());

    match root.join(MANIFEST_FILE_NAME).symlink_metadata() {
        Ok(_) => {
            return Err(FieldError::new(
                MANIFEST_FILE_NAME,
                "workspace root must not be a project",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(invalid(error)),
    }

    let table = workspace::read(root)?;
    profile::parse(&table)?;
    let entries = toml_fields::required(&table, "", "members", "an array", Value::as_array)?;

    if entries.is_empty() {
        return Err(FieldError::new("members", "expected at least one project"));
    }

    let mut seen = BTreeSet::new();
    let mut members = Vec::new();

    for (index, entry) in entries.iter().enumerate() {
        let field = format!("members[{index}]");
        let member = entry.as_str().ok_or_else(|| {
            FieldError::new(&field, format!("expected a path string, got {entry:?}"))
        })?;
        let field = format!("{field} ({member:?})");

        if !seen.insert(member) {
            return Err(FieldError::new(field, "duplicate member"));
        }

        check_path(root, member).map_err(|error| FieldError::new(&field, error.to_string()))?;
        let directory = root.join(member);
        let manifest = Manifest::read(&directory)
            .map_err(|error| FieldError::new(&field, error.to_string()))?;

        if let Some(name) = selected {
            Profile::resolve(&directory, &manifest.profiles, name)
                .map_err(|error| FieldError::new(&field, error.to_string()))?;
        }

        members.push(member.to_owned());
    }

    Ok(members)
}

fn check_path(root: &Path, member: &str) -> io::Result<()> {
    let mut directory = root.to_owned();

    for part in member.split('/') {
        if matches!(part, "" | "." | "..") || part.chars().any(char::is_control) {
            return Err(io::Error::other(
                "expected a relative path below the workspace root",
            ));
        }

        directory.push(part);

        if !directory.symlink_metadata()?.is_dir() {
            return Err(io::Error::other("expected a directory without symlinks"));
        }
    }

    if !directory
        .join(MANIFEST_FILE_NAME)
        .symlink_metadata()
        .map_err(|error| io::Error::other(format!("{MANIFEST_FILE_NAME}: {error}")))?
        .is_file()
    {
        return Err(io::Error::other("expected a regular depbolt.toml"));
    }

    Ok(())
}

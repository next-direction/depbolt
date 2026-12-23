use std::io;
use std::path::Path;

use super::CliError;
use crate::project::workspace::{self, FILE};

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

    let members = workspace::read_members(start, selected)
        .map_err(|error| CliError::Workspace(format!("{}: {error}", path.display())))?;

    for (member, _) in members {
        // An earlier build may have changed a later member's directory.
        workspace::check_path(start, &member)
            .map_err(|error| CliError::Workspace(format!("{member}: {error}")))?;
        println!("==> {member}");
        command(&start.join(&member))
            .map_err(|error| CliError::Workspace(format!("{member}: {error}")))?;
    }

    Ok(())
}

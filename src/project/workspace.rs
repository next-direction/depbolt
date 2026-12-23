use std::fs;
use std::io;
use std::path::Path;

use toml::{Table, Value};

use super::profile::{self, Profiles};
use crate::toml_fields::{self, FieldError};

pub(crate) const FILE: &str = "depbolt-workspace.toml";

pub(crate) fn read(root: &Path) -> Result<Table, FieldError> {
    let input = fs::read_to_string(root.join(FILE))
        .map_err(|error| FieldError::new(FILE, error.to_string()))?;
    let table = input
        .parse::<Table>()
        .map_err(|error| FieldError::new(FILE, error.to_string()))?;
    toml_fields::check_keys(&table, "", &["members", "profile"])?;
    Ok(table)
}

pub(crate) fn profiles_for(project: &Path) -> io::Result<Profiles> {
    for root in project.ancestors().skip(1) {
        let path = root.join(FILE);

        match path.symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
            Ok(metadata) if !metadata.is_file() => {
                return Err(io::Error::other(format!(
                    "{}: expected a regular file",
                    path.display()
                )));
            }
            Ok(_) => {}
        }

        let invalid = |error: FieldError| io::Error::other(format!("{}: {error}", path.display()));
        let table = read(root).map_err(invalid)?;
        let entries = toml_fields::required(&table, "", "members", "an array", Value::as_array)
            .map_err(invalid)?;
        let relative = project.strip_prefix(root).expect("ancestor is a prefix");

        if entries
            .iter()
            .filter_map(Value::as_str)
            .any(|entry| entry == relative.as_os_str())
        {
            return profile::parse(&table).map_err(invalid);
        }

        break;
    }

    Ok(Profiles::new())
}

use std::collections::BTreeMap;
use std::env;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::project::workspace;

type Grants = BTreeMap<PathBuf, BTreeMap<String, PathBuf>>;

fn store() -> io::Result<PathBuf> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|path| path.join(".config"))
        })
        .ok_or_else(|| io::Error::other("no absolute user configuration directory"))?;
    Ok(base.join("depbolt").join("build-grants.json"))
}

fn read(path: &Path) -> io::Result<Grants> {
    match path.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Grants::new()),
        Err(error) => Err(error),
        Ok(meta) if meta.is_file() && meta.permissions().mode() & 0o077 == 0 => {
            Ok(serde_json::from_reader(File::open(path)?)?)
        }
        Ok(_) => Err(io::Error::other(
            "expected a private regular build-grants.json",
        )),
    }
}

pub(crate) fn manage(action: &str, name: Option<&str>) -> io::Result<()> {
    let path = store()?;
    let root = env::current_dir()?.canonicalize()?;

    if action == "list" && name.is_none() {
        for (workspace, entries) in read(&path)? {
            for (package, directory) in entries {
                println!("{workspace:?} {package} {directory:?}");
            }
        }

        return Ok(());
    }

    let usage = || {
        io::Error::other("expected permissions list | grant <vendor/name> | revoke <vendor/name>")
    };
    let name = name.ok_or_else(usage)?;
    let parent = path.parent().expect("user configuration directory");
    fs::create_dir_all(parent)?;

    if parent.canonicalize()?.starts_with(&root) {
        return Err(io::Error::other(
            "grant store must be outside the workspace",
        ));
    }

    let lock = File::open(parent)?;
    lock.lock()?;
    let mut grants = read(&path)?;

    match action {
        "grant" => {
            let members = workspace::read_members(&root, None)
                .map_err(|e| io::Error::other(e.to_string()))?;
            let mut matching = members.iter().filter(|(_, package)| package == name);
            let Some((member, _)) = matching.next() else {
                return Err(io::Error::other(format!("unknown workspace member {name}")));
            };

            if matching.next().is_some() || !name.contains('/') {
                return Err(io::Error::other("expected a unique qualified member name"));
            }

            let directory = root.join(member);
            println!("Granting builds for {name} at {directory:?} in {root:?}");
            grants
                .entry(root)
                .or_default()
                .insert(name.to_owned(), directory);
        }
        "revoke" => {
            grants
                .get_mut(&root)
                .and_then(|entries| entries.remove(name))
                .ok_or_else(|| io::Error::other("no matching grant in this workspace"))?;
            grants.retain(|_, entries| !entries.is_empty());
            println!("Revoking builds for {name} in {root:?}");
        }
        _ => return Err(usage()),
    }

    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut temp, &grants)?;
    temp.persist(path)?;
    Ok(())
}

pub(super) fn allowed(project: &Path, name: &str, directory: &Path) -> io::Result<bool> {
    let Some((root, _)) = workspace::enclosing(project)? else {
        return Ok(false);
    };
    let Ok(path) = store() else {
        return Ok(false);
    };

    if !path.try_exists()?
        || path.canonicalize()?.starts_with(root)
        || read(&path)?
            .get(root)
            .and_then(|entries| entries.get(name))
            .map(PathBuf::as_path)
            != Some(directory)
    {
        return Ok(false);
    }

    let members =
        workspace::read_members(root, None).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(members
        .iter()
        .any(|(member, package)| package == name && root.join(member) == directory))
}

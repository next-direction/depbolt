use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use super::BuiltApplication;
use super::cmake::BuildInputs;
use crate::manifest::Linkage;

// Only copy this build's exported targets. A previous build may have used other libraries.
pub(super) fn collect(work: &Path, inputs: &BuildInputs) -> io::Result<Vec<PathBuf>> {
    let directory = work.join("lib");
    let mut files = BTreeSet::new();

    for (index, library) in inputs.libraries.iter().enumerate() {
        if library.linkage != Linkage::Shared {
            continue;
        }

        let description = work.join(format!("runtime-{index}.txt"));
        let info = description.symlink_metadata()?;

        if !info.is_file() || info.len() > 8192 {
            return Err(io::Error::other("expected regular runtime metadata"));
        }

        let metadata = fs::read_to_string(description)?;
        let invalid = || {
            io::Error::other(format!(
                "{}: expected an installed shared library and a valid SONAME",
                library.target
            ))
        };
        let (source, soname) = metadata.split_once('\n').ok_or_else(invalid)?;
        let source = fs::canonicalize(source)?;

        if !source.starts_with(&library.prefix)
            || !source.is_file()
            || Path::new(soname).file_name() != Some(soname.as_ref())
            || soname.chars().any(char::is_control)
        {
            return Err(invalid());
        }

        super::ensure_directory(&directory)?;
        let path = directory.join(soname);

        if !files.insert(path.clone()) {
            return Err(io::Error::other(format!(
                "duplicate shared library {soname:?}"
            )));
        }

        copy(&source, &directory)?
            .persist(path)
            .map_err(|error| error.error)?;
    }

    Ok(files.into_iter().collect())
}

fn copy(source: &Path, directory: &Path) -> io::Result<tempfile::NamedTempFile> {
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    io::copy(&mut File::open(source)?, temporary.as_file_mut())?;
    temporary
        .as_file()
        .set_permissions(fs::Permissions::from_mode(0o755))?;
    temporary.as_file().sync_all()?;
    Ok(temporary)
}

pub(super) fn install(built: &BuiltApplication, prefix: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(prefix)?;
    let prefix = fs::canonicalize(prefix)?;
    let bin = prefix.join("bin");
    let lib = prefix.join("lib");
    super::ensure_directory(&bin)?;

    if !built.libraries.is_empty() {
        super::ensure_directory(&lib)?;
    }

    let mut published = Vec::new();
    let mut publish = |source: &Path, directory: &Path| -> io::Result<PathBuf> {
        let path = directory.join(source.file_name().expect("built artifact has a filename"));
        copy(source, directory)?
            .persist_noclobber(&path)
            .map_err(|error| {
                io::Error::new(
                    error.error.kind(),
                    format!("{}: {}", path.display(), error.error),
                )
            })?;
        published.push(path.clone());
        Ok(path)
    };

    let result = built
        .libraries
        .iter()
        .try_for_each(|source| publish(source, &lib).map(drop))
        .and_then(|()| publish(&built.executable, &bin));

    if result.is_err() {
        for path in published {
            if let Err(error) = fs::remove_file(&path) {
                eprintln!("Could not roll back {}: {error}", path.display());
            }
        }
    }

    result
}

// Never reuse a sandbox-writable CMake tree in a later host build.
pub(super) fn export(
    profile: &Path,
    executable: &Path,
    libraries: &[PathBuf],
) -> io::Result<(PathBuf, Vec<PathBuf>)> {
    if !executable.symlink_metadata()?.is_file() || executable.canonicalize()? != executable {
        return Err(io::Error::other(
            "expected a regular sandbox executable without symlinks",
        ));
    }

    let staging = tempfile::tempdir_in(profile)?;
    let output = profile.join("isolated");
    let next = staging.path().join("next");
    let bin = next.join("bin");
    let lib = next.join("lib");
    fs::create_dir(&next)?;
    fs::create_dir(&bin)?;
    fs::create_dir(&lib)?;
    let name = executable.file_name().expect("application target");
    copy(executable, &bin)?.persist(bin.join(name))?;
    let mut exported = Vec::new();

    for library in libraries {
        let filename = library.file_name().expect("runtime library");
        copy(library, &lib)?.persist(lib.join(filename))?;
        exported.push(output.join("lib").join(filename));
    }

    super::ensure_directory(&output)?;
    fs::rename(&output, staging.path().join("previous"))?;
    fs::rename(next, &output)?;
    Ok((output.join("bin").join(name), exported))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn sandbox_output_cannot_export_a_host_file_through_a_link() {
        let root = tempfile::tempdir().unwrap();
        let marker = root.path().join("marker");
        let target = root.path().join("app");
        fs::write(&marker, "outside").unwrap();
        symlink(marker, &target).unwrap();
        let error = export(root.path(), &target, &[]).unwrap_err();
        assert!(error.to_string().contains("without symlinks"));
        assert!(!root.path().join("isolated").exists());
    }
}

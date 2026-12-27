use std::collections::BTreeSet;
use std::fs::{self, File, TryLockError};
use std::io;
use std::os::unix::fs::{self as unix, PermissionsExt};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::identity::Fingerprint;

const DIRECTORY: &str = "artifacts-v1";

struct CacheLock(File);

impl Drop for CacheLock {
    fn drop(&mut self) {
        // A concurrently spawned child can hold a duplicate until exec.
        // Closing our descriptor alone would leave the lock held until then.
        let _ = self.0.unlock();
    }
}

pub(super) struct Cache {
    root: PathBuf,
    _guard: CacheLock,
}

impl Cache {
    pub fn open(base: &Path) -> io::Result<Self> {
        fs::create_dir_all(base)?;
        let root = base.join(DIRECTORY);
        super::ensure_directory(&root)?;
        let guard = File::open(&root)?;
        guard.lock_shared()?;
        Ok(Self {
            root,
            _guard: CacheLock(guard),
        })
    }

    pub fn resolve(
        &self,
        key: &str,
        name: &str,
        directory: &Path,
        build: impl FnOnce() -> io::Result<bool>,
    ) -> io::Result<bool> {
        let prefix = directory.join("install");
        let lock_path = self.root.join(format!("{key}.lock"));

        if fs::symlink_metadata(&lock_path).is_ok_and(|meta| !meta.is_file()) {
            return Err(io::Error::other("expected regular artifact lock file"));
        }

        let lock = File::options().create(true).append(true).open(lock_path)?;
        lock.lock()?;
        let _entry_guard = CacheLock(lock);
        let entry = self.root.join(key);

        match fs::symlink_metadata(&entry) {
            Ok(meta) => {
                if meta.is_dir() {
                    let private =
                        tempfile::tempdir_in(directory.parent().expect("package workspace"))?;
                    let copy = private.path().join("install");

                    if restore(&entry, key, &copy).is_ok() {
                        fs::create_dir(directory)?;
                        fs::rename(copy, prefix)?;
                        eprintln!("Cache hit {name}");
                        return Ok(true);
                    }

                    fs::remove_dir_all(&entry)?;
                } else {
                    fs::remove_file(&entry)?;
                }

                eprintln!("Discarded corrupt cache entry for {name}");
            }

            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }

        eprintln!("Cache miss {name}");

        if !build()? {
            eprintln!("Cache bypass {name}: untracked compiler inputs");
            return Ok(false);
        }

        let staging = tempfile::Builder::new()
            .prefix("stage-")
            .tempdir_in(&self.root)?;
        let digest = match copy_tree(&prefix, &staging.path().join("install"), key) {
            Ok(digest) => digest,
            Err(error) => {
                eprintln!("Cache bypass {name}: {error}");
                return Ok(false);
            }
        };
        fs::write(staging.path().join("sha256"), digest)?;
        fs::rename(staging.path(), entry)?;
        Ok(true)
    }
}

fn restore(entry: &Path, key: &str, copy: &Path) -> io::Result<()> {
    let checksum = entry.join("sha256");

    if fs::symlink_metadata(&checksum)?.is_file()
        && fs::symlink_metadata(&checksum)?.len() == 64
        && fs::read_to_string(checksum)? == copy_tree(&entry.join("install"), copy, key)?
    {
        return Ok(());
    }

    Err(io::Error::other("invalid artifact digest"))
}

pub(super) fn copy_tree(source: &Path, destination: &Path, key: &str) -> io::Result<String> {
    tree_digest(source, Some(destination), key)
}

// Keep Ninja's input paths and mtimes stable, but never trust a previous
// build directory in place of the newly prepared snapshot or installation.
pub(super) fn stage(source: &Path, inputs: &Path, name: &str) -> io::Result<PathBuf> {
    let Ok(digest) = tree_digest(source, None, name) else {
        return Ok(source.to_owned());
    };

    let package = inputs.join(name.replace('/', "+"));
    super::ensure_directory(&package)?;
    let target = package.join(&digest);

    if tree_digest(&target, None, name).is_ok_and(|hash| hash == digest) {
        return Ok(target);
    }

    let staging = tempfile::tempdir_in(inputs)?;
    fs::rename(&package, staging.path().join("previous"))?;
    fs::create_dir(&package)?;
    fs::rename(source, &target)?;
    Ok(target)
}

fn tree_digest(source: &Path, destination: Option<&Path>, key: &str) -> io::Result<String> {
    if !fs::symlink_metadata(source)?.is_dir() {
        return Err(io::Error::other("missing installation directory"));
    }

    let mut digest = Fingerprint::default();
    digest.field("build", key);
    copy_directory(source, destination, Path::new(""), &mut digest)?;
    Ok(digest.finish())
}

fn copy_directory(
    root: &Path,
    destination: Option<&Path>,
    relative: &Path,
    digest: &mut Fingerprint,
) -> io::Result<()> {
    let directory = root.join(relative);

    if let Some(destination) = destination {
        fs::create_dir(destination.join(relative))?;
    }

    let entries = fs::read_dir(&directory)?
        .map(|entry| entry.map(|e| e.file_name()))
        .collect::<io::Result<BTreeSet<_>>>()?;

    for name in entries {
        let child = relative.join(name);
        let source = root.join(&child);
        let target = destination.map(|dir| dir.join(&child));
        let meta = fs::symlink_metadata(&source)?;
        digest.field("path", child.as_os_str().as_encoded_bytes());
        digest.field("mode", meta.permissions().mode().to_le_bytes());

        if meta.is_dir() {
            copy_directory(root, destination, &child, digest)?;

            if let Some(target) = target {
                fs::set_permissions(target, meta.permissions())?;
            }
        } else if meta.is_file() {
            if source.extension().is_some_and(|ext| ext == "cmake") {
                let workspace = root.parent().expect("package directory");
                let path = workspace.as_os_str().as_encoded_bytes();

                if fs::read(&source)?
                    .windows(path.len())
                    .any(|part| part == path)
                {
                    return Err(io::Error::other("fixed path in CMake installation"));
                }
            }

            if let Some(target) = &target {
                fs::copy(&source, target)?;
            }

            let mut hash = Sha256::new();
            io::copy(
                &mut File::open(target.as_ref().unwrap_or(&source))?,
                &mut hash,
            )?;
            digest.field("content", hash.finalize());
        } else if meta.is_symlink() {
            let link = fs::read_link(&source)?;

            if link.file_name() != Some(link.as_os_str())
                || !source.canonicalize()?.starts_with(root.canonicalize()?)
            {
                return Err(io::Error::other("non-relocatable installation link"));
            }

            digest.field("link", link.as_os_str().as_encoded_bytes());

            if let Some(target) = target {
                unix::symlink(link, target)?;
            }
        } else {
            return Err(io::Error::other("unsupported installed file"));
        }
    }

    Ok(())
}

fn size(path: &Path) -> io::Result<u64> {
    let metadata = fs::symlink_metadata(path)?;

    if !metadata.is_dir() {
        return Ok(metadata.len());
    }

    let mut bytes = 0;

    for entry in fs::read_dir(path)? {
        bytes += size(&entry?.path())?;
    }

    Ok(bytes)
}

pub(crate) fn manage(base: &Path, clean: bool) -> io::Result<()> {
    let root = base.join(DIRECTORY);
    let mut count = 0;
    let mut bytes = 0;

    if root.try_exists()? {
        super::ensure_directory(&root)?;
        let guard = File::open(&root)?;

        if clean {
            guard.try_lock().map_err(|error| match error {
                TryLockError::WouldBlock => io::Error::other("artifact cache is in use"),
                TryLockError::Error(error) => error,
            })?;
        } else {
            guard.lock_shared()?;
        }

        let _directory_guard = CacheLock(guard);

        for item in fs::read_dir(root)? {
            let item = item?;
            let name = item.file_name();
            let name = name.to_string_lossy();
            let key = name.strip_suffix(".lock").unwrap_or(&name);

            if key.len() != 64
                || !key
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            {
                continue;
            }

            if name.ends_with(".lock") {
                if clean && item.file_type()?.is_file() {
                    fs::remove_file(item.path())?;
                }
            } else if item.file_type()?.is_dir() {
                bytes += size(&item.path())?;
                count += 1;

                if clean {
                    fs::remove_dir_all(item.path())?;
                }
            }
        }
    }

    let action = if clean { "Removed" } else { "Stored" };
    println!("{action} {count} artifacts ({bytes} bytes)");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_inputs_are_checked_even_when_the_path_matches() {
        let root = tempfile::tempdir().unwrap();
        let inputs = root.path().join("inputs");
        fs::create_dir(&inputs).unwrap();
        let fresh = || {
            let directory = tempfile::tempdir_in(root.path()).unwrap();
            fs::write(directory.path().join("value.hpp"), "original").unwrap();
            stage(directory.path(), &inputs, "api").unwrap()
        };
        let path = fresh();
        let header = path.join("value.hpp");
        let inode = |file: &Path| {
            use std::os::unix::fs::MetadataExt;
            fs::metadata(file).unwrap().ino()
        };
        let before = inode(&header);
        assert_eq!(path, fresh());
        assert_eq!(inode(&header), before);
        fs::write(&header, "changed").unwrap();
        assert_eq!(path, fresh());
        assert_eq!(fs::read_to_string(header).unwrap(), "original");
    }

    #[test]
    fn failed_build_and_untracked_inputs_leave_no_entry() {
        let root = tempfile::tempdir().unwrap();
        let cache = Cache::open(root.path()).unwrap();
        let key = "a".repeat(64);
        let work = root.path().join("package");

        let error = cache.resolve(&key, "example", &work, || {
            Err(io::Error::other("failed install"))
        });
        assert!(error.is_err());
        assert!(!cache.resolve(&key, "example", &work, || Ok(false)).unwrap());
        assert!(!cache.root.join(key).exists());
    }

    #[test]
    fn rejects_external_links_and_embedded_build_paths() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("package/install");
        fs::create_dir_all(&source).unwrap();
        unix::symlink("/etc/hosts", source.join("external")).unwrap();
        assert!(copy_tree(&source, &root.path().join("links"), "key").is_err());
        fs::remove_file(source.join("external")).unwrap();
        fs::write(
            source.join("Library.cmake"),
            source.as_os_str().as_encoded_bytes(),
        )
        .unwrap();
        assert!(copy_tree(&source, &root.path().join("paths"), "key").is_err());
    }

    #[test]
    fn cleanup_waits_for_independent_readers_but_not_inherited_descriptors() {
        let root = tempfile::tempdir().unwrap();
        let first = Cache::open(root.path()).unwrap();
        let second = Cache::open(root.path()).unwrap();
        // Model the duplicate descriptor held by a child until exec.
        let inherited = first._guard.0.try_clone().unwrap();
        drop(first);
        let busy = manage(root.path(), true).unwrap_err();
        assert_eq!(busy.to_string(), "artifact cache is in use");
        drop(second);
        manage(root.path(), true).expect("all independent readers have finished");
        drop(inherited);
    }

    #[test]
    fn cleanup_preserves_active_artifacts_and_unrelated_files() {
        let root = tempfile::tempdir().unwrap();
        let cache = Cache::open(root.path()).unwrap();
        let key = "b".repeat(64);
        let work = root.path().join("package");
        let unrelated = cache.root.join("unrelated");
        fs::write(&unrelated, "keep").unwrap();
        let source = root.path().join("local-v1");
        fs::create_dir(&source).unwrap();
        let stored = cache
            .resolve(&key, "example", &work, || {
                fs::create_dir_all(work.join("install"))?;
                fs::write(work.join("install/lib.a"), "library")?;
                Ok(true)
            })
            .unwrap();
        assert!(stored);
        let entry = cache.root.join(key);
        assert!(manage(root.path(), true).is_err());
        assert!(entry.exists());
        drop(cache);
        manage(root.path(), true).unwrap();
        assert!(!entry.exists());
        assert!(source.exists());
        assert!(unrelated.exists());
    }
}

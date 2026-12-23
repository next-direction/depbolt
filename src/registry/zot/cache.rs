use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use super::{QualifiedPackageName, ZotClient, digest, read_verified};

pub(crate) fn directory(root: &Path, repository: &str) -> PathBuf {
    root.join(&digest(repository.as_bytes())[7..])
}

impl ZotClient {
    /// Enables verified disk caching of immutable manifests, configs and archives under this directory.
    /// Catalogs and tag lists always come from Zot. Cache I/O and integrity failures
    /// are reported by the operation reading or writing the entry.
    pub fn with_cache(mut self, directory: PathBuf) -> Self {
        self.cache = Some(directory);
        self
    }

    pub(super) fn cached(
        &self,
        name: &QualifiedPackageName,
        expected: &str,
        size: Option<u64>,
        kind: &str,
        fetch: impl FnOnce() -> io::Result<Vec<u8>>,
    ) -> io::Result<Vec<u8>> {
        let Some(root) = &self.cache else {
            return fetch();
        };

        // Both lookup keys are derived from validated identifiers, never from URL paths.
        let directory = directory(root, &format!("{}/{name}", self.registry));
        let path = directory.join(&expected[7..]);

        match path.symlink_metadata() {
            Ok(meta) if meta.is_file() => {
                return read_verified(File::open(&path)?, expected, size, kind).map_err(|error| {
                    io::Error::new(error.kind(), format!("{}: {error}", path.display()))
                });
            }
            Ok(_) => return Err(super::invalid("expected a regular metadata cache file")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }

        let bytes = fetch()?;
        fs::create_dir_all(&directory)?;
        let mut file = tempfile::NamedTempFile::new_in(&directory)?;
        file.write_all(&bytes)?;
        file.persist(path)?;
        Ok(bytes)
    }
}

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

use flate2::Compression;
use flate2::bufread::GzDecoder;
use flate2::write::GzEncoder;
use tar::{Archive, Builder, EntryType, Header};

use super::{MAX_ARCHIVE, MAX_FILE, MAX_FILES, MAX_TAR, MIB, invalid};

pub(super) fn validate_path(path: &str) -> io::Result<()> {
    if path.len() > 256
        || path.contains('\\')
        || path.chars().any(char::is_control)
        || path.split('/').any(|part| {
            matches!(
                part,
                "" | "."
                    | ".."
                    | ".git"
                    | ".depbolt"
                    | ".ssh"
                    | ".gnupg"
                    | ".aws"
                    | ".env"
                    | ".netrc"
                    | "build"
                    | "target"
                    | "depbolt.lock"
                    | "depbolt-workspace.toml"
            ) || part.starts_with(".env.")
        })
    {
        return Err(invalid(format!("unsafe or reserved archive path {path:?}")));
    }

    Ok(())
}

pub(super) fn pack(
    root: &Path,
    files: &BTreeMap<String, u64>,
    manifest: Option<&str>,
) -> io::Result<Vec<u8>> {
    let mut tar = Builder::new(GzEncoder::new(Vec::new(), Compression::new(6)));

    for (name, size) in files {
        let mut header = Header::new_ustar();
        header.set_entry_type(EntryType::Regular);
        header.set_path(name)?;
        header.set_size(*size);
        header.set_mode(0o644);
        header.set_uid(0);
        header.set_gid(0);
        header.set_mtime(0);
        header.set_cksum();
        if name == crate::manifest::MANIFEST_FILE_NAME
            && let Some(text) = manifest
        {
            tar.append(&header, text.as_bytes())?;
            continue;
        }

        let file = File::open(root.join(name))?;
        let mut input = file.take(size + 1);
        tar.append(&header, &mut input)?;

        if input.limit() != 1 {
            return Err(invalid(format!(
                "source size changed while packing: {name}"
            )));
        }

        if tar.get_ref().get_ref().len() as u64 > MAX_ARCHIVE {
            return Err(invalid("compressed archive too large"));
        }
    }

    tar.into_inner()?.finish()
}

// Raw iteration exposes extension headers instead of applying path or size overrides.
// Never use permissions, ownership, links or extraction destinations supplied by tar.
pub(super) fn unpack(bytes: &[u8], root: &Path) -> io::Result<BTreeMap<String, u64>> {
    let mut tar = Archive::new(GzDecoder::new(bytes).take(MAX_TAR + 1));
    let mut files = BTreeMap::<String, u64>::new();
    let mut payload = 0;

    for entry in tar.entries()?.raw(true) {
        let mut entry = entry?;
        let header = entry.header();
        let size = header.size()?;

        if header.as_ustar().is_none()
            || header.entry_type() != EntryType::Regular
            || header.link_name_bytes().is_some()
            || header.mode()? != 0o644
            || header.uid()? != 0
            || header.gid()? != 0
            || header.mtime()? != 0
            || header.username_bytes().is_some_and(|s| !s.is_empty())
            || header.groupname_bytes().is_some_and(|s| !s.is_empty())
            || size > MAX_FILE
            || files.len() >= MAX_FILES
        {
            return Err(invalid("invalid ustar entry or size limit exceeded"));
        }

        let raw = header.path_bytes();
        let name = std::str::from_utf8(&raw).map_err(invalid)?;
        validate_path(name)?;
        payload += 512 + size.next_multiple_of(512);

        if payload + 1024 > MAX_TAR
            || (name == crate::manifest::MANIFEST_FILE_NAME && size > MIB)
            || files
                .last_key_value()
                .is_some_and(|(previous, _)| previous.as_str() >= name)
        {
            return Err(invalid("oversized, duplicate or unsorted archive entry"));
        }

        let path = root.join(name);
        files.insert(name.to_owned(), size);
        fs::create_dir_all(path.parent().expect("relative entry under temporary root"))?;
        let mut file = File::create_new(path)?;

        if io::copy(&mut entry, &mut file)? != size {
            return Err(invalid("truncated archive entry"));
        }
    }

    // tar consumes the first zero block. Drain through gzip's CRC and forbid
    // concatenated streams, nonzero trailing data and excessive padding.
    let mut stream = tar.into_inner();
    let mut block = [0; 512];
    stream.read_exact(&mut block)?;

    loop {
        if block != [0; 512] {
            return Err(invalid("unexpected trailing tar data"));
        }

        let count = stream.read(&mut block)?;

        if count == 0 {
            break;
        }
    }

    let total = MAX_TAR + 1 - stream.limit();

    if total < payload + 1024
        || total > MAX_TAR
        || !total.is_multiple_of(512)
        || !stream.into_inner().into_inner().is_empty()
    {
        return Err(invalid("invalid archive length"));
    }

    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(entries: &[(&str, EntryType, u64)]) -> Vec<u8> {
        let mut archive = Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));

        for (name, kind, size) in entries {
            let mut header = Header::new_ustar();
            header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
            header.set_entry_type(*kind);
            header.set_size(*size);
            header.set_mode(0o644);
            header.set_uid(0);
            header.set_gid(0);
            header.set_mtime(0);
            header.set_cksum();
            archive.append(&header, io::empty()).unwrap();
        }

        archive.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn rejects_special_entries_unsafe_paths_and_excessive_sizes() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("output");
        fs::create_dir(&root).unwrap();

        for name in [
            "../escape",
            "/absolute",
            "a/../b",
            "a//b",
            "a/./b",
            "a\\b",
            ".depbolt/config.toml",
            "a/.git/config",
        ] {
            let bytes = fixture(&[(name, EntryType::Regular, 0)]);
            assert!(unpack(&bytes, &root).is_err(), "{name}");
        }

        assert!(!temp.path().join("escape").exists());

        for kind in [
            EntryType::Symlink,
            EntryType::Link,
            EntryType::Directory,
            EntryType::Fifo,
            EntryType::XHeader,
            EntryType::GNULongName,
        ] {
            let bytes = fixture(&[("link", kind, 0)]);
            assert!(unpack(&bytes, &root).is_err(), "{kind:?}");
        }

        let oversized = fixture(&[("file", EntryType::Regular, MAX_FILE + 1)]);
        assert!(unpack(&oversized, &root).is_err());
        assert_eq!(fs::read_dir(root).unwrap().count(), 0);
    }

    #[test]
    fn rejects_duplicates_unsorted_files_truncation_and_trailing_streams() {
        let a = ("a", EntryType::Regular, 0);
        let b = ("b", EntryType::Regular, 0);
        let valid = fixture(&[a, b]);

        for bytes in [
            fixture(&[a, a]),
            fixture(&[b, a]),
            valid[..valid.len() - 1].to_vec(),
            valid.repeat(2),
        ] {
            let temp = tempfile::tempdir().unwrap();
            assert!(unpack(&bytes, temp.path()).is_err());
        }
    }
}

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;

use sha2::{Digest, Sha256};

use super::{BlobDescriptor, QualifiedPackageName, ZotClient, invalid, manifest};
use crate::manifest::features::{Plan, Request};
use crate::registry::index::{IndexEntry, PackageIndex};
use crate::registry::{self, RegistryPin, event, remote};
use crate::sources::LockedSourceAccess;

impl ZotClient {
    pub(crate) fn for_locked(
        url: &str,
        cache: &Path,
        access: LockedSourceAccess,
    ) -> io::Result<Self> {
        let client = match access {
            LockedSourceAccess::AllowFetch => Self::new(url)?,
            LockedSourceAccess::Offline => Self {
                registry: registry::registry_url(url)?,
                http: None,
                cache: None,
                trust: None,
                credentials: None,
            },
        };

        client.with_cache(cache.join("registry-v1")).with_trust()
    }

    pub(crate) fn locked_release(
        &self,
        name: &QualifiedPackageName,
        digest: &str,
        archive: &str,
        pin: &RegistryPin,
        plan: &Plan,
        request: Request,
    ) -> io::Result<(BlobDescriptor, event::Event)> {
        let (layer, event, index) = self.pinned_index(name, digest, archive)?;
        let mut metadata = remote::metadata(self.registry.clone(), index)?;
        let mut release = metadata
            .versions
            .remove(&pin.version)
            .ok_or_else(|| invalid("locked release version mismatch"))?;
        let (expected, inactive) = release.features.select(request)?;
        release
            .dependencies
            .retain(|child, _| !inactive.contains(child));
        release
            .registries
            .retain(|child, _| !inactive.contains(child));

        if expected != *plan
            || release.dependencies != pin.requirements
            || release.registries != pin.registries
        {
            return Err(invalid("locked graph differs from Zot release metadata"));
        }

        Ok((layer, event))
    }

    pub(crate) fn pinned_index(
        &self,
        name: &QualifiedPackageName,
        digest: &str,
        archive: &str,
    ) -> io::Result<(BlobDescriptor, event::Event, PackageIndex)> {
        let trust = self.trusted()?;
        let doc = self.verified_manifest(name, digest, digest)?;

        if doc.layer.media_type != manifest::SOURCE || doc.layer.digest != archive {
            return Err(invalid("locked archive digest or layer type mismatch"));
        }

        let config = self.config_bytes(name, &doc.config)?;
        let event = event::read(name, &config)?;
        doc.authenticate(&trust, &event)
            .map_err(|e| invalid(format!("locked release {name} {digest}: {e}")))?;

        // Only this immutable release participates. No tag list, yanks or newer releases.
        let mut index = PackageIndex::empty(name);
        index.record(
            IndexEntry {
                manifest_digest: digest,
                archive_digest: Some(archive),
                config: &config,
            },
            event::read(name, &config)?,
            trust.first_seen(name, digest),
        )?;
        Ok((doc.layer, event, index))
    }

    pub(crate) fn check_age(
        &self,
        security: &registry::age::Security,
        name: &QualifiedPackageName,
        digest: &str,
    ) -> io::Result<()> {
        let seen = self.trusted()?.first_seen(name, digest);
        security.check(
            self.registry.as_str(),
            name,
            digest,
            seen,
            jiff::Timestamp::now().as_second(),
        )
    }

    pub(crate) fn archive(
        &self,
        name: &QualifiedPackageName,
        layer: &BlobDescriptor,
    ) -> io::Result<()> {
        if layer.size > crate::registry::distribution::MAX_ARCHIVE {
            return Err(invalid("archive exceeds compressed size limit"));
        }

        let cache = self
            .cache
            .as_ref()
            .ok_or_else(|| invalid("missing archive cache"))?;
        let directory = super::cache::directory(cache, &format!("{}/{name}", self.registry));
        let path = directory.join(&layer.digest[7..]);

        match path.symlink_metadata() {
            Ok(meta) if meta.is_file() => {
                return verify(File::open(&path)?, io::sink(), layer);
            }
            Ok(_) => return Err(invalid("expected a regular archive cache file")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }

        let path_part = format!("/v2/{}/{name}/blobs/{}", self.prefix(), layer.digest);
        let url = self.registry.join(&path_part).map_err(invalid)?;
        let response = self.get(&url, "application/octet-stream")?;
        super::check_header(&response, &layer.digest, "archive")?;

        if response
            .content_length()
            .is_some_and(|size| size != layer.size)
        {
            return Err(invalid("archive size mismatch"));
        }

        fs::create_dir_all(&directory)?;
        let mut file = tempfile::NamedTempFile::new_in(&directory)?;
        verify(response, &mut file, layer)?;
        file.persist(path)?;
        Ok(())
    }
}

fn verify(mut input: impl Read, mut output: impl Write, layer: &BlobDescriptor) -> io::Result<()> {
    let mut hash = Sha256::new();
    let mut remaining = layer.size;
    let mut buffer = [0; 65536];

    loop {
        let count = input.read(&mut buffer)?;

        if count == 0 {
            break;
        }

        remaining = remaining
            .checked_sub(count as u64)
            .ok_or_else(|| invalid("archive size mismatch"))?;
        hash.update(&buffer[..count]);
        output.write_all(&buffer[..count])?;
    }

    if remaining != 0 {
        return Err(invalid("archive size mismatch"));
    }

    if format!("sha256:{:x}", hash.finalize()) != layer.digest {
        return Err(invalid("archive digest mismatch"));
    }

    Ok(())
}

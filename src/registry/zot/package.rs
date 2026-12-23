use std::io;
use std::num::NonZeroUsize;

use super::{BlobDescriptor, MAX_METADATA_BYTES, ZotClient, manifest};
use crate::registry::index::{IndexEntry, PackageIndex};
use crate::registry::{self, QualifiedPackageName, SearchHit};

impl ZotClient {
    /// Searches this registry's catalog and loads only matching package indexes.
    /// The page size applies to tag lists. No source archives are fetched.
    /// Rejects blank queries before network access. Any catalog or index error
    /// aborts the search without returning partial results.
    pub fn search(&self, query: &str, tag_page_size: NonZeroUsize) -> io::Result<Vec<SearchHit>> {
        if query.trim().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "empty registry search query",
            ));
        }

        let client = self.clone().with_trust()?;
        let catalog = client.catalog()?;
        registry::search(
            self.prefix(),
            catalog.iter().map(String::as_str),
            query,
            |name| client.package_index(name, tag_page_size),
        )
    }

    /// Reads one repository's complete v1 index without downloading any layers.
    ///
    /// Fails without a partial index on transport, integrity or metadata errors.
    /// Requires a pinned registry root. Refreshes signed trust state and excludes
    /// unauthorized events before resolving versions.
    /// Each manifest and config is limited to 4 MiB.
    pub fn package_index(
        &self,
        name: &QualifiedPackageName,
        page_size: NonZeroUsize,
    ) -> io::Result<PackageIndex> {
        let trust = self.trusted()?;
        let tags = self.event_tags(name, page_size)?;
        let mut index = PackageIndex::empty(name);

        for tag in tags {
            let manifest = self.event_manifest(name, &tag)?;
            let config = self.config_bytes(name, &manifest.config)?;
            let event = registry::event::read(name, &config)?;
            let archive_digest = (manifest.layer.media_type == manifest::SOURCE)
                .then_some(manifest.layer.digest.as_str());

            if matches!(event.kind, registry::event::Kind::Release(_)) != archive_digest.is_some() {
                return Err(super::invalid(
                    "archive digest required only for release entries",
                ));
            }

            if let Err(error) = manifest.authenticate(&trust, &event) {
                eprintln!(
                    "rejected {name} {} {}: {error}",
                    event.version, manifest.digest
                );
                index.reject(event);
                continue;
            }

            index.record(
                IndexEntry {
                    manifest_digest: &manifest.digest,
                    archive_digest,
                    config: &config,
                },
                event,
                trust.first_seen(name, &manifest.digest),
            )?;
        }

        Ok(index)
    }

    pub(super) fn config_bytes(
        &self,
        name: &QualifiedPackageName,
        descriptor: &BlobDescriptor,
    ) -> io::Result<Vec<u8>> {
        if descriptor.size > MAX_METADATA_BYTES {
            return Err(super::invalid("config exceeds 4 MiB"));
        }

        self.cached(
            name,
            &descriptor.digest,
            Some(descriptor.size),
            "config",
            || {
                let path = format!("/v2/{}/{name}/blobs/{}", self.prefix(), descriptor.digest);
                let url = self.registry.join(&path).map_err(super::invalid)?;
                let response = self.get(&url, "application/octet-stream")?;
                super::verified_bytes(
                    response,
                    &descriptor.digest,
                    Some(descriptor.size),
                    "config",
                )
            },
        )
    }
}

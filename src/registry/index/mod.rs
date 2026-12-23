use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use std::io;

use semver::Version;
use uuid::Uuid;

use super::QualifiedPackageName;
use super::event::{self, Kind, Release};

#[cfg(test)]
mod tests;

/// One manifest and its verified config from the caller's repository.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IndexEntry<'a> {
    /// Digest of the original OCI manifest bytes.
    pub manifest_digest: &'a str,
    /// Digest of the compressed sources, absent for withdrawal events.
    pub archive_digest: Option<&'a str>,
    /// Original JSON blob, without the OCI envelope.
    pub config: &'a [u8],
}

/// Eligibility for new resolutions. A conflict takes precedence over a yank.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Status {
    Available,
    Yanked,
    Conflict,
    Untrusted,
}

/// Metadata and both immutable references for a single release.
#[derive(Debug)]
#[non_exhaustive]
pub struct IndexedRelease {
    pub metadata: Release,
    pub manifest_digest: String,
    pub archive_digest: String,
    pub(crate) first_seen: Option<i64>,
}

/// Complete view of one package from one registry.
#[derive(Debug)]
pub struct PackageIndex {
    name: QualifiedPackageName,
    versions: BTreeMap<Version, VersionState>,
}

#[derive(Debug, Default)]
struct VersionState {
    releases: Vec<IndexedRelease>,
    rejected_release: bool,
    unsafe_yank: bool,
    yanks: BTreeSet<Uuid>,
    unyanks: BTreeSet<Uuid>,
}

impl VersionState {
    fn status(&self) -> Option<Status> {
        match self.releases.len() {
            0 if self.rejected_release => Some(Status::Untrusted),
            0 => None,
            1 if self.unsafe_yank => Some(Status::Untrusted),
            1 if self.yanks.is_subset(&self.unyanks) => Some(Status::Available),
            1 => Some(Status::Yanked),
            _ => Some(Status::Conflict),
        }
    }
}

impl PackageIndex {
    /// Reads all entries from a single registry repository without performing I/O.
    ///
    /// The caller verifies the OCI manifest and blob bytes before calling this method.
    /// Returns InvalidData for invalid configs, inconsistent digests or a different
    /// package name. No partial index is returned on failure.
    pub fn read<'a>(
        name: &QualifiedPackageName,
        entries: impl IntoIterator<Item = IndexEntry<'a>>,
    ) -> io::Result<Self> {
        let mut seen = BTreeMap::new();
        let mut index = Self::empty(name);

        for entry in entries {
            match seen.entry(entry.manifest_digest) {
                Entry::Occupied(previous) if previous.get() == &entry => continue,
                Entry::Occupied(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("inconsistent data for {}", entry.manifest_digest),
                    ));
                }
                Entry::Vacant(slot) => {
                    slot.insert(entry);
                }
            }

            index.insert_unique(entry)?;
        }

        Ok(index)
    }

    pub(super) fn empty(name: &QualifiedPackageName) -> Self {
        Self {
            name: name.clone(),
            versions: BTreeMap::new(),
        }
    }

    // Local inputs are deduplicated above. Zot supplies one tag per manifest digest.
    pub(super) fn insert_unique(&mut self, entry: IndexEntry<'_>) -> io::Result<()> {
        super::check_digest(entry.manifest_digest)?;
        let event = event::read(&self.name, entry.config)?;
        self.record(entry, event, None)
    }

    pub(super) fn retain_candidates(
        &mut self,
        mut allow: impl FnMut(&QualifiedPackageName, &IndexedRelease) -> bool,
    ) {
        self.versions.retain(|_, state| {
            state.status() != Some(Status::Available) || allow(&self.name, &state.releases[0])
        });
    }

    pub(super) fn reject(&mut self, event: event::Event) {
        let state = self.versions.entry(event.version).or_default();

        match event.kind {
            Kind::Release(_) => state.rejected_release = true,
            Kind::Yank { .. } => state.unsafe_yank = true,
            Kind::Unyank { .. } => {}
        }
    }

    pub(super) fn record(
        &mut self,
        entry: IndexEntry<'_>,
        event: event::Event,
        first_seen: Option<i64>,
    ) -> io::Result<()> {
        let state = self.versions.entry(event.version).or_default();

        match (event.kind, entry.archive_digest) {
            (Kind::Release(metadata), Some(archive)) => {
                super::check_digest(archive)?;
                state.releases.push(IndexedRelease {
                    metadata,
                    first_seen,
                    manifest_digest: entry.manifest_digest.to_owned(),
                    archive_digest: archive.to_owned(),
                });
            }
            (Kind::Yank { id, .. }, None) => {
                state.yanks.insert(id);
            }
            (Kind::Unyank { yank_id }, None) => {
                state.unyanks.insert(yank_id);
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "archive digest required only for release entries",
                ));
            }
        }

        Ok(())
    }

    /// The qualified package name checked against every config.
    pub fn name(&self) -> &QualifiedPackageName {
        &self.name
    }

    /// Returns None when no release has been published for this version.
    pub fn status(&self, version: &Version) -> Option<Status> {
        self.versions.get(version)?.status()
    }

    pub(crate) fn statuses(&self) -> impl DoubleEndedIterator<Item = (&Version, Status)> {
        self.versions
            .iter()
            .filter_map(|(version, state)| state.status().map(|status| (version, status)))
    }

    /// Iterates candidates for new resolutions in ascending SemVer order.
    pub fn available(&self) -> impl DoubleEndedIterator<Item = (&Version, &IndexedRelease)> {
        self.versions.iter().filter_map(|(version, state)| {
            if state.status() == Some(Status::Available) {
                state.releases.first().map(|release| (version, release))
            } else {
                None
            }
        })
    }
}

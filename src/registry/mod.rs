use std::io;

mod address;
pub(crate) use address::registry_url;

pub mod distribution;
/// Reading individual remote registry configurations.
pub mod event;
/// Evaluating one package repository for new resolutions.
pub mod index;

pub(crate) mod age;
mod json;
mod local;
mod metadata;
mod name;
pub(crate) mod remote;
mod search;
mod zot;

pub use local::LocalIndex;
pub use metadata::{IndexId, PackageId, PackageMetadata, RegistryPin, Release, ReleaseSource};
pub use name::QualifiedPackageName;
pub use search::{SearchHit, search};
pub use zot::trust;
pub use zot::{BlobDescriptor, EventManifest, ZotClient};

/// Reads package metadata from a single index without fetching source code.
pub trait MetadataProvider {
    /// Returns all releases or an error for invalid names, unavailable or invalid metadata.
    fn package(&self, name: &str) -> io::Result<PackageMetadata>;
}

pub(crate) const CENTRAL: &str = "https://registry.depbolt.dev/depbolt";
pub(crate) const DEFAULT_REGISTRY: &str = match option_env!("DEPBOLT_DEFAULT_REGISTRY") {
    Some(url) => url,
    None => CENTRAL,
};

pub(crate) fn repository_cache(root: &std::path::Path, repository: &str) -> std::path::PathBuf {
    zot::cache::directory(&root.join("registry-v1"), repository)
}

pub(crate) fn valid_sha256_hex(hex: &str) -> bool {
    hex.len() == 64
        && hex
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

pub(crate) fn check_digest(digest: &str) -> io::Result<()> {
    if digest.strip_prefix("sha256:").is_some_and(valid_sha256_hex) {
        return Ok(());
    }

    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid SHA-256 digest",
    ))
}

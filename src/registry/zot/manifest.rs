use std::io;

use reqwest::header::CONTENT_TYPE;
use serde::Deserialize;

use super::{Object, ZotClient, invalid};
use crate::registry::{self, QualifiedPackageName};

pub(super) const MEDIA: &str = "application/vnd.oci.image.manifest.v1+json";
pub(super) const EVENT: &str = "application/vnd.depbolt.event.v1";
pub(super) const CONFIG: &str = "application/vnd.depbolt.event.config.v1+json";
pub(super) const SOURCE: &str = "application/vnd.depbolt.source.v1.tar+gzip";
const EMPTY: &str = "application/vnd.oci.empty.v1+json";

/// Expected bytes of a blob in the same repository as its manifest.
#[derive(Debug, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct BlobDescriptor {
    /// OCI media type.
    pub media_type: String,
    /// SHA-256 digest including the algorithm prefix.
    pub digest: String,
    /// Unmodified blob length in bytes.
    pub size: u64,
}

/// A digest-checked v1 manifest. Publisher and blob verification are separate.
#[derive(Debug)]
#[non_exhaustive]
pub struct EventManifest {
    /// SHA-256 digest of the original manifest bytes.
    pub digest: String,
    /// Event metadata.
    pub config: BlobDescriptor,
    /// Source archive or OCI empty object.
    pub layer: BlobDescriptor,
    pub(super) annotations: serde_json::Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    #[serde(default)]
    annotations: serde_json::Value,
    schema_version: u32,
    media_type: String,
    artifact_type: String,
    config: Object<BlobDescriptor>,
    layers: [Object<BlobDescriptor>; 1],
}

impl ZotClient {
    /// Fetches one manifest by v1 tag without loading any blobs.
    ///
    /// Rejects invalid tags before sending a request. Fails on transport errors,
    /// unexpected response headers, more than 4 MiB, digest mismatch or invalid
    /// v1 manifest structure.
    pub fn event_manifest(
        &self,
        name: &QualifiedPackageName,
        tag: &str,
    ) -> io::Result<EventManifest> {
        let hex = tag
            .strip_prefix("v1-")
            .filter(|hex| registry::valid_sha256_hex(hex))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid v1 event tag"))?;
        self.verified_manifest(name, tag, &format!("sha256:{hex}"))
    }

    pub(super) fn verified_manifest(
        &self,
        name: &QualifiedPackageName,
        reference: &str,
        expected: &str,
    ) -> io::Result<EventManifest> {
        registry::check_digest(expected)?;
        let bytes = self.cached(name, expected, None, "manifest", || {
            self.fetch_manifest(name, reference, expected)
        })?;
        parse(&bytes, expected.to_owned())
    }

    fn fetch_manifest(
        &self,
        name: &QualifiedPackageName,
        tag: &str,
        expected: &str,
    ) -> io::Result<Vec<u8>> {
        let path = format!("/v2/{}/{name}/manifests/{tag}", self.prefix());
        let url = self.registry.join(&path).map_err(invalid)?;
        let response = self.get(&url, MEDIA)?;
        let headers = response.headers();
        let mut types = headers.get_all(CONTENT_TYPE).iter();
        let media = types
            .next()
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next());

        if !media.is_some_and(|value| value.trim().eq_ignore_ascii_case(MEDIA))
            || types.next().is_some()
        {
            return Err(invalid("expected OCI image manifest Content-Type"));
        }

        super::verified_bytes(response, expected, None, "manifest")
    }
}

fn parse(bytes: &[u8], digest_value: String) -> io::Result<EventManifest> {
    let Object(doc): Object<Manifest> = serde_json::from_slice(bytes).map_err(invalid)?;
    let Object(config) = doc.config;
    let [Object(layer)] = doc.layers;

    if doc.schema_version != 2
        || doc.media_type != MEDIA
        || doc.artifact_type != EVENT
        || config.media_type != CONFIG
    {
        return Err(invalid("expected depbolt v1 event manifest and config"));
    }

    registry::check_digest(&config.digest)?;
    registry::check_digest(&layer.digest)?;

    match layer.media_type.as_str() {
        SOURCE => {}
        EMPTY if layer.size == 2 && layer.digest == super::digest(b"{}") => {}
        _ => return Err(invalid("invalid depbolt event layer")),
    }

    Ok(EventManifest {
        digest: digest_value,
        annotations: doc.annotations,
        config,
        layer,
    })
}

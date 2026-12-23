use std::io::{self, Read};

use reqwest::StatusCode;
use reqwest::header::CONTENT_TYPE;
use serde::Deserialize;

use super::super::{
    BlobDescriptor, MAX_METADATA_BYTES, Object, ZotClient, manifest, verified_bytes,
};
use super::{digest, invalid};
use crate::registry;

const MEDIA: &str = "application/vnd.depbolt.trust.v1+json";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    schema_version: u8,
    media_type: String,
    config: Object<BlobDescriptor>,
    #[serde(rename = "layers")]
    _layers: [(); 0],
}

impl ZotClient {
    pub(super) fn trust_bytes(&self) -> io::Result<Vec<u8>> {
        let base = self
            .registry
            .join(&format!("/v2/{}/0-trust/", self.prefix()))
            .map_err(invalid)?;
        let response = self.get(
            &base.join("manifests/current").map_err(invalid)?,
            manifest::MEDIA,
        )?;
        let mut bytes = Vec::new();
        response.take(16385).read_to_end(&mut bytes)?;

        if bytes.len() > 16384 {
            return Err(invalid("oversized trust manifest"));
        }

        let Object(doc): Object<Manifest> = serde_json::from_slice(&bytes)?;
        let Object(blob) = doc.config;

        if doc.schema_version != 2
            || doc.media_type != manifest::MEDIA
            || blob.media_type != MEDIA
            || blob.size > MAX_METADATA_BYTES
        {
            return Err(invalid("unexpected trust manifest"));
        }

        registry::check_digest(&blob.digest)?;
        let url = base
            .join(&format!("blobs/{}", blob.digest))
            .map_err(invalid)?;
        let response = self.get(&url, "application/octet-stream")?;
        verified_bytes(response, &blob.digest, Some(blob.size), "trust bundle")
    }

    pub(super) fn put_trust(&self, bytes: Vec<u8>) -> io::Result<()> {
        let base = self
            .registry
            .join(&format!("/v2/{}/0-trust/", self.prefix()))
            .map_err(invalid)?;
        let hash = digest(&bytes);
        let doc = serde_json::json!({
            "schemaVersion":2,"mediaType":manifest::MEDIA,"layers":[],
            "config":{"mediaType":MEDIA,"digest":hash,"size":bytes.len()}
        });
        self.upload_blob(&base.join("blobs/uploads/").map_err(invalid)?, bytes, &hash)?;
        let request = self
            .http
            .as_ref()
            .expect("online trust writer")
            .put(base.join("manifests/current").map_err(invalid)?)
            .header(CONTENT_TYPE, manifest::MEDIA)
            .body(serde_json::to_vec(&doc)?);
        let response = self
            .authorize(request)
            .send()
            .map_err(|e| io::Error::other(e.without_url()))?;

        if response.status() != StatusCode::CREATED || digest(&self.trust_bytes()?) != hash {
            return Err(invalid(format!(
                "trust publication failed verification ({})",
                response.status()
            )));
        }

        Ok(())
    }
}

use std::io;
use std::num::NonZeroUsize;

use reqwest::StatusCode;
use reqwest::blocking::{RequestBuilder, Response};
use reqwest::header::{CONTENT_TYPE, LOCATION};
use serde_json::json;
use url::Url;

use super::{MAX_METADATA_BYTES, ZotClient, check_header, digest, invalid, manifest, signature};
use crate::registry::distribution::Package;
use crate::registry::event::Event;

impl ZotClient {
    pub(super) fn authorize(&self, request: RequestBuilder) -> RequestBuilder {
        match &self.credentials {
            Some((user, password)) => request.basic_auth(user, Some(password)),
            None => request,
        }
    }

    pub(crate) fn publish(
        mut self,
        user: String,
        password: String,
        selected: Option<&str>,
        package: Package,
    ) -> io::Result<()> {
        self = self.with_trust()?;
        let config = digest(&package.config);
        let archive = digest(&package.archive);
        let created = format!("{:.0}", jiff::Timestamp::now());
        let annotations = signature::release_annotations(&package.event, &created)?;
        let bytes = self.sign(&package.event.name, json!({
            "schemaVersion": 2,
            "annotations": annotations,
            "mediaType": manifest::MEDIA,
            "artifactType": manifest::EVENT,
            "config": {"mediaType": manifest::CONFIG, "digest": config, "size": package.config.len()},
            "layers": [{"mediaType": manifest::SOURCE, "digest": archive, "size": package.archive.len()}]
        }), selected)?;

        if bytes.len() as u64 > MAX_METADATA_BYTES
            || package.config.len() as u64 > MAX_METADATA_BYTES
        {
            return Err(invalid("release metadata exceeds 4 MiB"));
        }

        let expected = digest(&bytes);
        let event = &package.event;
        let audit = format!(
            "user={user} registry={} package={} version={} manifest={expected}",
            self.registry, event.name, event.version
        );
        self.credentials = Some((user, password));
        self.cache = None;
        eprintln!("publish start {audit}");
        let result = self.upload(package, &config, &archive, &bytes, &expected);
        let outcome = if result.is_ok() { "verified" } else { "failed" };
        eprintln!("publish {outcome} {audit}");
        result
    }

    fn upload(
        &self,
        package: Package,
        config: &str,
        archive: &str,
        bytes: &[u8],
        expected: &str,
    ) -> io::Result<()> {
        let event = package.event;
        let page = NonZeroUsize::new(100).expect("positive page size");
        let index = self.package_index(&event.name, page)?;

        if index.status(&event.version).is_some() {
            return Err(invalid("version already published"));
        }

        let base = self
            .registry
            .join(&format!("/v2/{}/{}/", self.prefix(), event.name))
            .map_err(invalid)?;
        let uploads = base.join("blobs/uploads/").map_err(invalid)?;
        self.upload_blob(&uploads, package.config, config)?;
        self.upload_blob(&uploads, package.archive, archive)?;
        let tag = format!("v1-{}", &expected[7..]);
        let target = base.join(&format!("manifests/{tag}")).map_err(invalid)?;
        self.commit(&event, &tag, target, bytes, expected)?;
        let index = self.package_index(&event.name, page)?;

        if !index
            .available()
            .any(|(version, item)| version == &event.version && item.manifest_digest == expected)
        {
            return Err(invalid(
                "published release missing, withdrawn or conflicting after upload",
            ));
        }

        Ok(())
    }

    pub(super) fn upload_blob(
        &self,
        uploads: &Url,
        bytes: Vec<u8>,
        expected: &str,
    ) -> io::Result<()> {
        let http = self.http.as_ref().expect("online publisher");
        let response = self
            .authorize(http.post(uploads.clone()))
            .send()
            .map_err(transport)?;
        require(&response, StatusCode::ACCEPTED)?;
        let mut locations = response.headers().get_all(LOCATION).iter();
        let location = locations
            .next()
            .and_then(|v| v.to_str().ok())
            .filter(|_| locations.next().is_none())
            .ok_or_else(|| invalid("missing or ambiguous upload location"))?;
        let mut url = upload_url(uploads, location)?;
        url.query_pairs_mut().append_pair("digest", expected);
        let request = http
            .put(url)
            .header(CONTENT_TYPE, "application/octet-stream")
            .body(bytes);
        let response = self.authorize(request).send().map_err(transport)?;
        require(&response, StatusCode::CREATED)?;
        check_header(&response, expected, "blob upload")
    }

    fn commit(
        &self,
        event: &Event,
        tag: &str,
        target: Url,
        bytes: &[u8],
        expected: &str,
    ) -> io::Result<()> {
        let http = self.http.as_ref().expect("online publisher");

        for attempt in 0..2 {
            let request = http
                .put(target.clone())
                .header(CONTENT_TYPE, manifest::MEDIA)
                .body(bytes.to_vec());

            match self.authorize(request).send() {
                Ok(response) if !response.status().is_server_error() => {
                    require(&response, StatusCode::CREATED)?;
                    return check_header(&response, expected, "manifest upload");
                }
                _ => match self.event_manifest(&event.name, tag) {
                    Ok(_) => return Ok(()),
                    Err(error) if error.kind() == io::ErrorKind::NotFound && attempt == 0 => {
                        continue;
                    }
                    Err(error) => return Err(error),
                },
            }
        }

        Err(invalid("could not verify manifest upload"))
    }
}

fn transport(error: reqwest::Error) -> io::Error {
    io::Error::other(error.without_url())
}

fn require(response: &Response, expected: StatusCode) -> io::Result<()> {
    let status = response.status();

    if status != expected {
        return Err(invalid(format!("registry upload returned {status}")));
    }

    Ok(())
}

fn upload_url(base: &Url, location: &str) -> io::Result<Url> {
    let url = base.join(location).map_err(invalid)?;
    let id = url.path().strip_prefix(base.path()).unwrap_or_default();

    if url.origin() != base.origin()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || id.is_empty()
        || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(invalid("unsafe registry upload location"));
    }

    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_is_bound_to_the_same_repository() {
        let base = Url::parse("https://example.org/v2/team/a/b/blobs/uploads/").unwrap();
        assert!(upload_url(&base, "/v2/team/a/b/blobs/uploads/ab-123").is_ok());

        for target in [
            "//evil.invalid/v2/team/a/b/blobs/uploads/id",
            "../id",
            "id?digest=x",
            "id#x",
            "id%2fother",
            "id/other",
            "",
        ] {
            assert!(upload_url(&base, target).is_err(), "{target}");
        }
    }
}

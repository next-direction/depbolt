use std::collections::{BTreeSet, HashSet};
use std::io::{self, Read};
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::time::Duration;

use reqwest::StatusCode;
use reqwest::blocking::{Client, Response};
use reqwest::header::{ACCEPT, HeaderMap, LINK};
use reqwest::redirect::Policy;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use url::Url;

use super::QualifiedPackageName;
use super::json::Object;

mod archive;
pub(super) mod cache;
mod manifest;
mod package;
mod publish;
mod signature;
pub mod trust;
pub use manifest::{BlobDescriptor, EventManifest};

#[cfg(test)]
mod tests;

/// Blocking Zot client. Reads anonymously outside the publication operation.
#[derive(Clone)]
pub struct ZotClient {
    http: Option<Client>,
    credentials: Option<(String, String)>,
    registry: Url,
    cache: Option<PathBuf>,
    trust: Option<std::sync::Arc<trust::Verified>>,
}

#[derive(Deserialize)]
struct CatalogPage {
    repositories: Vec<String>,
}

#[derive(Deserialize)]
struct TagPage {
    name: String,
    tags: Vec<String>,
}

impl ZotClient {
    /// Accepts a canonical HTTPS registry URL including the repository prefix.
    /// Fails for invalid identifiers or if the HTTP client cannot be initialized.
    pub fn new(registry: &str) -> io::Result<Self> {
        let registry = super::registry_url(registry)?;
        let http = Client::builder()
            .https_only(true)
            .redirect(Policy::none())
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(io::Error::other)?;

        Ok(Self {
            http: Some(http),
            credentials: None,
            registry,
            cache: None,
            trust: None,
        })
    }

    /// The prefix to pass to the registry name search.
    pub fn prefix(&self) -> &str {
        self.registry.path().trim_start_matches('/')
    }

    /// Reads all repository paths before prefix and package filtering.
    /// Fails without partial results on HTTP, JSON or pagination errors,
    /// including catalogs exceeding 10,000 pages or 64 MiB in total.
    pub fn catalog(&self) -> io::Result<Vec<String>> {
        let url = self.registry.join("/v2/_catalog").map_err(invalid)?;
        self.list(url, None, |body| {
            let Object(page): Object<CatalogPage> =
                serde_json::from_slice(body).map_err(invalid)?;
            Ok(page.repositories)
        })
    }

    /// Lists unique v1 event tags directly from the package repository.
    /// Uses the catalog's transport and size limits. Fails if any page names a
    /// different repository or any reserved tag has an invalid digest.
    /// Manifest bytes must still be verified before trusting an event.
    pub fn event_tags(
        &self,
        name: &QualifiedPackageName,
        page_size: NonZeroUsize,
    ) -> io::Result<BTreeSet<String>> {
        let repository = format!("{}/{name}", self.prefix());
        let mut url = self
            .registry
            .join(&format!("/v2/{repository}/tags/list"))
            .map_err(invalid)?;
        url.query_pairs_mut()
            .append_pair("n", &page_size.to_string());

        let tags = self.list(url, Some(page_size), |body| {
            let Object(page): Object<TagPage> = serde_json::from_slice(body).map_err(invalid)?;

            if page.name != repository {
                return Err(invalid(format!("expected tag list for {repository}")));
            }

            Ok(page.tags)
        })?;

        let mut events = BTreeSet::new();

        for tag in tags {
            if let Some(hex) = tag.strip_prefix("v1-") {
                if !super::valid_sha256_hex(hex) {
                    return Err(invalid(format!("invalid v1 event tag in {repository}")));
                }

                events.insert(tag);
            }
        }

        Ok(events)
    }

    fn list(
        &self,
        mut current: Url,
        mut tag_page_size: Option<NonZeroUsize>,
        decode: impl Fn(&[u8]) -> io::Result<Vec<String>>,
    ) -> io::Result<Vec<String>> {
        let mut seen = HashSet::new();
        let mut entries = Vec::new();
        let mut remaining = 64 * 1024 * 1024;

        loop {
            if seen.len() >= 10_000 || !seen.insert(current.clone()) {
                return Err(invalid("registry pagination cycle or page limit exceeded"));
            }

            if tag_page_size.is_some() {
                let mut sizes = current.query_pairs().filter(|(key, _)| key == "n");

                if let Some((_, value)) = sizes.next() {
                    tag_page_size = Some(
                        value
                            .parse()
                            .map_err(|_| invalid("invalid tag page size"))?,
                    );
                }

                if sizes.next().is_some() {
                    return Err(invalid("ambiguous tag page size"));
                }
            }

            let response = match self.get(&current, "application/json") {
                Err(error)
                    if self.credentials.is_some()
                        && tag_page_size.is_some()
                        && seen.len() == 1
                        && error.kind() == io::ErrorKind::NotFound =>
                {
                    return Ok(Vec::new());
                }
                result => result?,
            };
            let next = next_page(&current, response.headers())?;
            let mut body = Vec::new();
            response.take(remaining + 1).read_to_end(&mut body)?;

            if body.len() as u64 > remaining {
                return Err(invalid("registry list exceeds 64 MiB"));
            }

            remaining -= body.len() as u64;

            let page = decode(&body)?;
            let next = match (next, tag_page_size) {
                (None, Some(size)) if page.len() >= size.get() => {
                    // Advance with the raw last tag, even when depbolt will ignore it.
                    let last = page.last().expect("a full page has at least one tag");
                    let mut url = current.clone();
                    url.query_pairs_mut()
                        .clear()
                        .append_pair("n", &size.to_string())
                        .append_pair("last", last);
                    Some(url)
                }
                (link, _) => link,
            };

            entries.extend(page);

            let Some(url) = next else {
                return Ok(entries);
            };

            current = url;
        }
    }

    fn get(&self, url: &Url, accept: &str) -> io::Result<Response> {
        let request = self
            .http
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "offline registry cache miss"))?
            .get(url.clone())
            .header(ACCEPT, accept);
        let response = self
            .authorize(request)
            .send()
            .map_err(|error| io::Error::other(error.without_url()))?;
        let status = response.status();

        let kind = match status {
            StatusCode::OK => return Ok(response),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => io::ErrorKind::PermissionDenied,
            StatusCode::NOT_FOUND => io::ErrorKind::NotFound,
            _ => io::ErrorKind::InvalidData,
        };

        Err(io::Error::new(
            kind,
            format!("registry GET {} returned {status}", url.path()),
        ))
    }
}

const MAX_METADATA_BYTES: u64 = 4 * 1024 * 1024;

pub(super) fn digest(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn verified_bytes(
    response: Response,
    expected: &str,
    size: Option<u64>,
    kind: &str,
) -> io::Result<Vec<u8>> {
    check_header(&response, expected, kind)?;
    read_verified(response, expected, size, kind)
}

fn check_header(response: &Response, expected: &str, kind: &str) -> io::Result<()> {
    let mut digests = response.headers().get_all("docker-content-digest").iter();

    if digests
        .next()
        .is_some_and(|value| value.as_bytes() != expected.as_bytes())
        || digests.next().is_some()
    {
        return Err(invalid(format!(
            "unexpected Docker-Content-Digest for {kind}"
        )));
    }

    Ok(())
}

fn read_verified(
    reader: impl Read,
    expected: &str,
    size: Option<u64>,
    kind: &str,
) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(size.unwrap_or(MAX_METADATA_BYTES) + 1)
        .read_to_end(&mut bytes)?;

    if size.is_some_and(|size| bytes.len() as u64 != size) {
        return Err(invalid(format!("{kind} size mismatch for {expected}")));
    }

    if bytes.len() as u64 > MAX_METADATA_BYTES {
        return Err(invalid(format!("{kind} exceeds 4 MiB")));
    }

    if digest(&bytes) != expected {
        return Err(invalid(format!("{kind} digest mismatch for {expected}")));
    }

    Ok(bytes)
}

fn invalid(message: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

// Zot emits <target>; rel="next". Split only outside targets and quoted parameters.
fn next_page(current: &Url, headers: &HeaderMap) -> io::Result<Option<Url>> {
    let mut next = None;

    for value in headers.get_all(LINK) {
        let mut rest = value.to_str().map_err(invalid)?;

        loop {
            let (target, params) = rest
                .trim_start()
                .strip_prefix('<')
                .and_then(|link| link.split_once('>'))
                .ok_or_else(|| invalid("invalid registry Link target"))?;
            rest = params.trim_start();
            let mut relation = None;

            while let Some(param) = rest.strip_prefix(';') {
                let (name, value) = param
                    .split_once('=')
                    .ok_or_else(|| invalid("invalid Link parameter"))?;
                let name = name.trim();
                let value = value.trim_start();

                if name.is_empty() || name.contains([',', ';']) {
                    return Err(invalid("invalid Link parameter name"));
                }

                let (value, tail) = if let Some(quoted) = value.strip_prefix('"') {
                    quoted
                        .split_once('"')
                        .ok_or_else(|| invalid("unterminated Link parameter"))?
                } else {
                    value.split_at(value.find([',', ';']).unwrap_or(value.len()))
                };

                if name.eq_ignore_ascii_case("rel") && relation.replace(value.trim()).is_some() {
                    return Err(invalid("duplicate Link relation"));
                }

                rest = tail.trim_start();
            }

            let rel = relation
                .filter(|rel| !rel.is_empty())
                .ok_or_else(|| invalid("missing Link relation"))?;

            if rel
                .split_ascii_whitespace()
                .any(|r| r.eq_ignore_ascii_case("next"))
            {
                let url = current.join(target).map_err(invalid)?;

                if next.is_some()
                    || url.origin() != current.origin()
                    || url.path() != current.path()
                    || !url.username().is_empty()
                    || url.password().is_some()
                    || url.fragment().is_some()
                {
                    return Err(invalid("ambiguous or unsafe registry next page"));
                }

                next = Some(url);
            }

            if rest.is_empty() {
                break;
            }

            rest = rest
                .strip_prefix(',')
                .ok_or_else(|| invalid("invalid Link separator"))?;
        }
    }

    Ok(next)
}

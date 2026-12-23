use semver::Version;
use serde_json::{Value, json};

use super::*;
use crate::registry::index::{PackageIndex, Status};

const BASE: &str = "/v2/team/cpp/next-direction/demo-core";
const HEADERS: &str = "Content-Type: application/vnd.oci.image.manifest.v1+json\r\n";

struct Entry {
    manifest: Value,
    body: String,
    headers: String,
}

impl Entry {
    fn new(index: usize) -> Self {
        let fixtures: Value =
            serde_json::from_str(include_str!("../../../../docs/examples/remote-index.json"))
                .unwrap();
        let item = &fixtures[index];
        let body = item["config"].to_string();
        let hash = digest(body.as_bytes());
        let layer = if let Some(archive) = item["archive-digest"].as_str() {
            json!({"mediaType":"application/vnd.depbolt.source.v1.tar+gzip",
                   "size":999,"digest":archive})
        } else {
            json!({"mediaType":"application/vnd.oci.empty.v1+json",
                   "size":2,"digest":digest(b"{}")})
        };
        let manifest = json!({
            "schemaVersion":2, "mediaType":manifest::MEDIA,
            "artifactType":"application/vnd.depbolt.event.v1",
            "config":{"mediaType":"application/vnd.depbolt.event.config.v1+json",
                      "size":body.len(),"digest":hash},
            "layers":[layer]
        });
        Self {
            manifest: signature::fixture_signature(manifest, "https://example.org/team/cpp"),
            body,
            headers: format!("Docker-Content-Digest: {hash}\r\n"),
        }
    }

    fn tag(&self) -> String {
        format!("v1-{}", &digest(self.manifest.to_string().as_bytes())[7..])
    }
}

fn package_replies(entries: &[Entry]) -> Vec<(String, &str, String)> {
    let tags: Vec<_> = entries.iter().map(Entry::tag).collect();
    let page = json!({"name":"team/cpp/next-direction/demo-core","tags":tags}).to_string();
    let mut replies = vec![(format!("{BASE}/tags/list?n=100"), "", page)];
    let mut sorted: Vec<_> = entries.iter().collect();
    sorted.sort_by_key(|entry| entry.tag());

    for entry in sorted {
        replies.push((
            format!("{BASE}/manifests/{}", entry.tag()),
            HEADERS,
            entry.manifest.to_string(),
        ));
        let hash = entry.manifest["config"]["digest"].as_str().unwrap();
        replies.push((
            format!("{BASE}/blobs/{hash}"),
            entry.headers.as_str(),
            entry.body.clone(),
        ));
    }

    replies
}

fn serve_replies<T>(
    replies: &[(String, &str, String)],
    request: impl FnOnce(&ZotClient) -> io::Result<T>,
) -> io::Result<T> {
    let replies: Vec<_> = replies
        .iter()
        .map(|(path, headers, body)| (path.as_str(), 200, *headers, body.as_str()))
        .collect();
    super::serve("", &replies, request)
}

fn load(entries: &[Entry]) -> io::Result<PackageIndex> {
    serve_replies(&package_replies(entries), |client| {
        let name = "next-direction/demo-core".parse().unwrap();
        client.package_index(&name, NonZeroUsize::new(100).unwrap())
    })
}

#[test]
fn builds_index_from_verified_configs_without_fetching_any_layers() {
    let entries = [0, 1, 3, 4, 5].map(Entry::new);
    let index = load(&entries).unwrap();
    assert_eq!(index.status(&Version::new(0, 1, 0)), Some(Status::Yanked));
    let available: Vec<_> = index.available().collect();
    assert_eq!(available.len(), 1);
    let (version, release) = available[0];
    assert_eq!(version, &Version::new(0, 1, 1));
    assert_eq!(release.metadata.dependencies.len(), 2);
    assert_eq!(
        release.manifest_digest,
        digest(entries[1].manifest.to_string().as_bytes())
    );
    assert_eq!(release.archive_digest, format!("sha256:{}", "d".repeat(64)));

    let restored = load(&[0, 3, 4].map(Entry::new)).unwrap();
    assert_eq!(
        restored.status(&Version::new(0, 1, 0)),
        Some(Status::Available)
    );
    assert_eq!(load(&[]).unwrap().available().count(), 0);
}

#[test]
fn checks_declared_size_and_header_before_using_config() {
    for delta in [-1, 1] {
        let mut entry = Entry::new(0);
        entry.manifest["config"]["size"] = json!(entry.body.len() as i64 + delta);
        let err = load(&[entry]).unwrap_err();
        assert!(err.to_string().contains("size mismatch"), "{err}");
    }

    let mut entry = Entry::new(0);
    entry.headers = format!("Docker-Content-Digest: {}\r\n", digest(b"other"));
    let err = load(&[entry]).unwrap_err();
    assert!(err.to_string().contains("Docker-Content-Digest"), "{err}");
}

#[test]
fn rejects_same_size_tampering_after_a_valid_entry() {
    let mut entries = [Entry::new(0), Entry::new(1)];
    entries.sort_by_key(Entry::tag);
    let last = &mut entries[1];
    last.body = last.body.replace("C++20", "C++23");
    let err = load(&entries).unwrap_err();
    assert!(err.to_string().contains("config digest mismatch"), "{err}");
}

#[test]
fn rejects_wrong_package_and_layer_kind_even_for_verified_configs() {
    assert_eq!(
        load(&[Entry::new(2)]).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );

    for (event, layer) in [(0, 3), (3, 0), (4, 0)] {
        let mut entry = Entry::new(event);
        entry.manifest["layers"] = Entry::new(layer).manifest["layers"].clone();
        let err = load(&[entry]).unwrap_err();
        assert!(err.to_string().contains("archive digest"), "{err}");
    }
}

#[test]
fn searches_paginated_catalog_and_loads_only_unique_matches() {
    let first = json!({"repositories":[
        "team/cpp2/vendor/demo-core", "team/cpp/vendor/demo-core/extra",
        "team/cpp/next-direction/demo-common"
    ]});
    let last = json!({"repositories":[
        "team/cpp/next-direction/demo-core", "team/cpp/next-direction/demo-core"
    ]});
    let entries = [0, 1, 3].map(Entry::new);
    let mut replies = vec![
        (
            "/v2/_catalog".to_owned(),
            "Link: <?page=2>; rel=next\r\n",
            first.to_string(),
        ),
        ("/v2/_catalog?page=2".to_owned(), "", last.to_string()),
    ];
    replies.extend(package_replies(&entries));
    let hits = serve_replies(&replies, |client| {
        client.search("  DEMO-core ", NonZeroUsize::new(100).unwrap())
    })
    .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].name.to_string(), "next-direction/demo-core");
    assert_eq!(hits[0].version, Version::new(0, 1, 1));
    assert_eq!(
        hits[0].description,
        "C++20 library for formatting structured records."
    );
}

#[test]
fn omits_yanked_packages_and_propagates_later_index_errors() {
    let catalog = json!({"repositories":["team/cpp/next-direction/demo-core"]});
    let entries = [0, 3].map(Entry::new);
    let mut replies = vec![("/v2/_catalog".to_owned(), "", catalog.to_string())];
    replies.extend(package_replies(&entries));
    let size = NonZeroUsize::new(100).unwrap();
    let hits = serve_replies(&replies, |client| client.search("demo", size)).unwrap();
    assert!(hits.is_empty());

    let entries = [Entry::new(1)];
    let mut replies = vec![(
        "/v2/_catalog".to_owned(),
        "",
        json!({"repositories":[
            "team/cpp/next-direction/demo-core","team/cpp/other/demo"
        ]})
        .to_string(),
    )];
    replies.extend(package_replies(&entries));
    replies.push((
        "/v2/team/cpp/other/demo/tags/list?n=100".to_owned(),
        "",
        "{}".to_owned(),
    ));
    let err = serve_replies(&replies, |client| client.search("demo", size)).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
}

#[test]
fn rejects_blank_query_before_catalog_request() {
    let err = super::serve("", &[], |client| {
        client.search(" \t ", NonZeroUsize::new(10).unwrap())
    })
    .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
}

#[test]
fn refreshes_tags_but_reuses_verified_manifests_and_configs_after_yank() {
    let dir = tempfile::tempdir().unwrap();
    let entries = [Entry::new(0), Entry::new(3)];
    let mut replies = package_replies(&entries[..1]);
    let second = package_replies(&entries);
    replies.push(second[0].clone());
    replies.extend(package_replies(&entries[1..]).into_iter().skip(1));

    serve_replies(&replies, |client| {
        let client = client.clone().with_cache(dir.path().to_owned());
        let name = "next-direction/demo-core".parse().unwrap();
        let load = || client.package_index(&name, NonZeroUsize::new(100).unwrap());
        let version = Version::new(0, 1, 0);
        assert_eq!(load()?.status(&version), Some(Status::Available));
        assert_eq!(load()?.status(&version), Some(Status::Yanked));
        Ok(())
    })
    .unwrap();
}

#[test]
fn detects_same_size_cache_corruption_before_reusing_either_object() {
    for kind in ["manifest", "config"] {
        let dir = tempfile::tempdir().unwrap();
        let entries = [Entry::new(0)];
        let mut replies = package_replies(&entries);
        replies.push(replies[0].clone());

        let error = serve_replies(&replies, |client| {
            let client = client.clone().with_cache(dir.path().to_owned());
            let name = "next-direction/demo-core".parse().unwrap();
            let load = || client.package_index(&name, NonZeroUsize::new(100).unwrap());
            load()?;
            let original = match kind {
                "manifest" => entries[0].manifest.to_string(),
                _ => entries[0].body.clone(),
            };
            let directory = std::fs::read_dir(dir.path())?.next().unwrap()?.path();
            let path = directory.join(&digest(original.as_bytes())[7..]);
            assert_eq!(std::fs::read_to_string(&path)?, original);
            std::fs::write(path, vec![b'x'; original.len()])?;
            load()
        })
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&format!("{kind} digest mismatch")),
            "{error}"
        );
    }
}

#[test]
fn excludes_untrusted_releases_without_losing_valid_versions() {
    for mode in ["missing", "unknown", "wrong", "layer", "origin", "extra"] {
        let mut bad = Entry::new(1);

        match mode {
            "missing" => {
                bad.manifest.as_object_mut().unwrap().remove("annotations");
            }
            "unknown" => {
                bad.manifest["annotations"]["dev.depbolt.key"] = json!("ab".repeat(32));
            }
            "wrong" => {
                bad.manifest["annotations"]["dev.depbolt.signature"] = json!("00".repeat(64));
            }
            "origin" => {
                bad.manifest.as_object_mut().unwrap().remove("annotations");
                bad.manifest =
                    signature::fixture_signature(bad.manifest, "https://example.org/other");
            }
            "layer" => {
                bad.manifest["layers"][0]["digest"] = json!(digest(b"replacement"));
            }
            _ => {
                bad.manifest["annotations"]["extra"] = json!("copy");
            }
        }

        let index = load(&[Entry::new(0), bad]).unwrap();
        assert_eq!(
            index.status(&Version::new(0, 1, 1)),
            Some(Status::Untrusted),
            "{mode}"
        );
        assert_eq!(
            index.available().next_back().unwrap().0,
            &Version::new(0, 1, 0)
        );
    }
}

#[test]
fn untrusted_withdrawals_never_make_a_version_available() {
    let version = Version::new(0, 1, 0);
    let mut yank = Entry::new(3);
    yank.manifest["annotations"] = Value::Null;
    let blocked = load(&[Entry::new(0), yank, Entry::new(4)]).unwrap();
    assert_eq!(blocked.status(&version), Some(Status::Untrusted));

    let mut undo = Entry::new(4);
    undo.manifest["annotations"] = Value::Null;
    let withdrawn = load(&[Entry::new(0), Entry::new(3), undo]).unwrap();
    assert_eq!(withdrawn.status(&version), Some(Status::Yanked));
}

fn annotated_entry() -> Entry {
    let mut entry = Entry::new(1);
    entry.manifest["annotations"] = json!({
        "org.opencontainers.image.title": "next-direction/demo-core 0.1.1",
        "org.opencontainers.image.vendor": "next-direction",
        "org.opencontainers.image.version": "0.1.1",
        "org.opencontainers.image.description": "C++20 library for formatting structured records.",
        "org.opencontainers.image.licenses": "LicenseRef-Example",
        "org.opencontainers.image.created": "2026-12-22T09:00:00Z"
    });
    entry.manifest = signature::fixture_signature(entry.manifest, "https://example.org/team/cpp");
    entry
}

#[test]
fn accepts_legacy_and_annotated_releases_in_the_same_index() {
    let index = load(&[Entry::new(0), annotated_entry()]).unwrap();
    assert_eq!(index.available().count(), 2);
}

#[test]
fn rejects_modified_or_inconsistent_annotations() {
    for (field, value) in [
        ("created", "2026-12-22T09:00:01Z"),
        ("created", "yesterday"),
        ("vendor", "another"),
        ("source", "https://example.org"),
        ("licenses", "MIT"),
        ("title", "incorrect"),
        ("version", "1.2.3"),
        ("description", "other"),
    ] {
        let mut entry = annotated_entry();
        entry.manifest["annotations"][format!("org.opencontainers.image.{field}")] = json!(value);
        let index = load(&[entry]).unwrap();
        assert_eq!(
            index.status(&Version::new(0, 1, 1)),
            Some(Status::Untrusted),
            "{field}"
        );
    }

    let mut entry = annotated_entry();
    let fields = entry.manifest["annotations"].as_object_mut().unwrap();
    fields.remove("dev.depbolt.key");
    fields.remove("dev.depbolt.signature");
    fields.insert("org.opencontainers.image.vendor".into(), json!("another"));
    entry.manifest = signature::fixture_signature(entry.manifest, "https://example.org/team/cpp");
    assert_eq!(load(&[entry]).unwrap().available().count(), 0);
}

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::*;

const HEADERS: &str = "Content-Type: application/vnd.oci.image.manifest.v1+json\r\n";
const EMPTY_DIGEST: &str =
    "sha256:44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a";

fn document() -> Value {
    json!({
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "artifactType": "application/vnd.depbolt.event.v1",
        "config": {
            "mediaType": "application/vnd.depbolt.event.config.v1+json",
            "digest": format!("sha256:{}", "a".repeat(64)),
            "size": 321,
            "urls": ["https://example.invalid/config"]
        },
        "layers": [{
            "mediaType": "application/vnd.oci.empty.v1+json",
            "digest": EMPTY_DIGEST,
            "size": 2
        }]
    })
}

fn fetch(original: &str, headers: &str, body: &str) -> io::Result<EventManifest> {
    let tag = format!("v1-{:x}", Sha256::digest(original));
    let path = format!("/v2/team/cpp/vendor/lib/manifests/{tag}");
    super::serve(&path, &[("", 200, headers, body)], |client| {
        client.event_manifest(&"vendor/lib".parse().unwrap(), &tag)
    })
}

#[test]
fn accepts_both_layer_types_without_fetching_blobs() {
    let mut doc = document();
    let body = doc.to_string();
    let manifest = fetch(&body, HEADERS, &body).unwrap();
    assert_eq!(
        manifest.digest,
        format!("sha256:{:x}", Sha256::digest(&body))
    );
    assert_eq!(manifest.config.size, 321);
    assert_eq!(manifest.layer.digest, EMPTY_DIGEST);

    doc["layers"][0] = json!({
        "mediaType": "application/vnd.depbolt.source.v1.tar+gzip",
        "digest": format!("sha256:{}", "b".repeat(64)),
        "size": 999
    });
    let body = doc.to_string();
    let headers = format!(
        "Content-Type: {}; charset=utf-8\r\nDocker-Content-Digest: sha256:{:x}\r\n",
        manifest::MEDIA,
        Sha256::digest(&body)
    );
    let manifest = fetch(&body, &headers, &body).unwrap();
    assert_eq!(manifest.layer.size, 999);
}

#[test]
fn checks_exact_bytes_even_with_matching_digest_header() {
    let body = document().to_string();
    let headers = format!(
        "{HEADERS}Docker-Content-Digest: sha256:{:x}\r\n",
        Sha256::digest(&body)
    );
    let err = fetch(&body, &headers, &format!("{body}\n")).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(err.to_string().contains("digest mismatch"));
}

#[test]
fn rejects_missing_wrong_or_ambiguous_headers() {
    let body = document().to_string();
    let digest = format!(
        "Docker-Content-Digest: sha256:{:x}\r\n",
        Sha256::digest(&body)
    );

    for headers in [
        String::new(),
        "Content-Type: application/json\r\n".to_owned(),
        format!("{HEADERS}{HEADERS}"),
        format!("{HEADERS}Docker-Content-Digest: {EMPTY_DIGEST}\r\n"),
        format!("{HEADERS}{digest}{digest}"),
    ] {
        assert_eq!(
            fetch(&body, &headers, &body).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}

#[test]
fn rejects_invalid_structure_even_when_digest_matches() {
    let doc = document();
    let layer = &doc["layers"][0];

    for (pointer, value) in [
        ("/schemaVersion", json!(1)),
        ("/mediaType", json!("application/json")),
        ("/artifactType", json!("unknown")),
        ("/config/mediaType", json!("application/json")),
        ("/config/digest", json!("sha256:abc")),
        ("/config/size", json!(-1)),
        ("/layers", json!([])),
        ("/layers", json!([layer, layer])),
        ("/layers/0", json!([layer["mediaType"], EMPTY_DIGEST, 2])),
        ("/layers/0/mediaType", json!("application/json")),
        ("/layers/0/size", json!(3)),
        ("/layers/0/digest", doc["config"]["digest"].clone()),
    ] {
        let mut bad = doc.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        let body = bad.to_string();
        assert_eq!(
            fetch(&body, HEADERS, &body).unwrap_err().kind(),
            io::ErrorKind::InvalidData,
            "{pointer}"
        );
    }

    let body = doc
        .to_string()
        .replace("\"size\":2", "\"size\":2,\"size\":2");
    assert_eq!(
        fetch(&body, HEADERS, &body).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}

#[test]
fn rejects_invalid_tag_before_request() {
    let client = ZotClient::new("https://example.invalid/team").unwrap();
    let name = "vendor/lib".parse().unwrap();

    for tag in ["latest", "v1-123", "../tags/list"] {
        assert_eq!(
            client.event_manifest(&name, tag).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
}

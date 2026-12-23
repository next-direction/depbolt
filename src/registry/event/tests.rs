use super::*;
use serde_json::{Value, json};

fn parse(input: &[u8]) -> io::Result<Event> {
    let name = "next-direction/demo-core".parse().expect("valid test name");
    read(&name, input)
}

fn config() -> Value {
    json!({
        "kind": "release", "schema-version": 1, "name": "next-direction/demo-core",
        "version": "1.2.3-rc.1", "description": "Test package", "license": "MIT OR Apache-2.0"
    })
}

fn reject(value: &Value) {
    let input = value.to_string();
    let error = parse(input.as_bytes()).expect_err(&input);
    assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{input}");
}

#[test]
fn reads_each_config_without_requiring_the_fixture_wrapper() {
    let entries: Vec<Value> =
        serde_json::from_str(include_str!("../../../docs/examples/remote-index.json"))
            .expect("valid test fixture");
    let events: Vec<_> = entries
        .iter()
        .map(|entry| {
            let config = &entry["config"];
            let name = config["name"]
                .as_str()
                .expect("name")
                .parse()
                .expect("valid name");
            let event = read(&name, config.to_string().as_bytes()).expect("valid config");
            assert_eq!(event.name, name);
            assert_eq!(event.version.to_string(), config["version"]);
            event.kind
        })
        .collect();
    let [
        Kind::Release(_),
        Kind::Release(release),
        Kind::Release(_),
        Kind::Yank { id, .. },
        Kind::Unyank { yank_id },
        Kind::Yank { id: other, .. },
    ] = events.as_slice()
    else {
        panic!("unexpected fixture events");
    };
    assert_eq!(id, yank_id);
    assert_ne!(id, other);
    let fmt = &release.dependencies[&"fmtlib/fmt".parse().expect("qualified name")];
    assert_eq!(
        fmt.registry.as_ref().map(Url::as_str),
        Some("https://registry.depbolt.dev/depbolt")
    );
    assert_eq!(fmt.version.to_string(), "^11.2.0");
    assert!(fmt.default_features && !fmt.optional && fmt.features.is_empty());
    assert_eq!(fmt.linkage, Linkage::Static);
    let common = &release.dependencies[&"next-direction/demo-common"
        .parse()
        .expect("qualified name")];
    assert!(common.registry.is_none());
}

#[test]
fn preserves_both_architectures_and_feature_options() {
    let mut value = config();
    value["features"] = json!({"logging":{"default":true,"dependencies":["org/log"]},"build":{}});
    value["dependencies"] = json!({"org/log":{"version":"1.0.0","optional":true,
        "features":["color"],"default-features":false,"linkage":"shared"}});
    value["target"] = json!({
        "linux-x86_64":{"dependencies":{"org/lib":{"version":"1.0.0"}}},
        "linux-aarch64":{"dependencies":{"org/lib":{"version":"2.0.0"}}}
    });
    let event = parse(value.to_string().as_bytes()).expect("valid release");
    let Kind::Release(release) = event.kind else {
        panic!("expected release");
    };
    assert_eq!(release.target.len(), 2);
    assert!(release.features["logging"].default);
    let request = &release.dependencies[&"org/log".parse().expect("qualified name")];
    assert!(request.optional && !request.default_features && request.features.contains("color"));
    assert_eq!(request.linkage, Linkage::Shared);
}

#[test]
fn rejects_malformed_or_mismatched_metadata() {
    for (field, bad) in [
        ("schema-version", json!(2)),
        ("schema-version", json!("1")),
        ("name", json!("other/demo-core")),
        ("version", json!("1.2.3+build")),
        ("description", json!("  ")),
        ("description", json!("\x1b[2J")),
        ("description", json!("a\nb")),
        ("repository", Value::Null),
        ("repository", json!("https://user@example.org")),
        ("homepage", json!("javascript:alert(1)")),
        ("homepage", json!(false)),
        ("license", json!("NotALicense")),
        ("license", json!("LicenseRef-")),
        ("kind", json!("delete")),
        ("yanked", json!(false)),
        ("id", json!("bad")),
        ("dependencies", Value::Null),
        ("features", json!({"valid":[]})),
        ("dependencies", json!({"org/lib":["1.0.0"]})),
        ("features", json!({"Bad":{}})),
        ("features", json!({"a":{"dependencies":["org/missing"]}})),
        ("target", json!({"linux-arm":{}})),
        (
            "target",
            json!({"linux-aarch64":{"dependencies":{"org/lib":{"version":"*"}}}}),
        ),
    ] {
        let mut value = config();
        value[field] = bad;
        reject(&value);
    }

    for field in [
        "kind",
        "schema-version",
        "name",
        "version",
        "description",
        "license",
    ] {
        let mut value = config();
        value.as_object_mut().expect("object").remove(field);
        reject(&value);
    }

    assert!(parse(b"{").is_err());
    assert!(parse(&[0xff]).is_err());
}

#[test]
fn rejects_duplicate_fields_even_inside_dependency_maps() {
    let valid = config().to_string();

    for fields in [
        r#""version":"2.0.0""#,
        r#""dependencies":{"org/lib":{"version":"1.0.0"},"org/lib":{"version":"2.0.0"}}"#,
    ] {
        let duplicate = format!("{{{fields},{}", &valid[1..]);
        assert!(parse(duplicate.as_bytes()).is_err(), "{duplicate}");
    }
}

#[test]
fn rejects_invalid_requirements_and_unreachable_optional_edges() {
    for request in [
        json!({"path":"../lib"}),
        json!({"version":"*"}),
        json!({"version":"1.0.0","git":"repo"}),
        json!({"version":"1.0.0","optional":true}),
        json!({"version":"1.0.0","features":["a","a"]}),
        json!({"version":"1.0.0","linkage":"auto"}),
        json!({"version":"1.0.0","registry":null}),
    ] {
        let mut value = config();
        value["dependencies"] = json!({"org/lib":request});
        reject(&value);
    }

    let mut value = config();
    value["dependencies"] = json!({"org/lib":{"version":"1.0.0"}});
    value["target"] = json!({"linux-aarch64":{"dependencies":{"org/lib":{"version":"1.0.0"}}}});
    reject(&value);
}

#[test]
fn requires_canonical_external_registry_identifiers() {
    let mut value = config();
    value["dependencies"] =
        json!({"org/lib":{"version":"1.0.0","registry":"https://example.org:8443/team/cpp"}});
    parse(value.to_string().as_bytes()).expect("canonical URL");

    for bad in [
        "alias",
        "http://example.org/team",
        "https://example.org",
        "https://example.org/team/",
        "https://example.org/a/../team",
        "https://example.org/team?query",
        "https://example.org/team#fragment",
        "https://user@example.org/team",
        "https://example.org:443/team",
        "https://example.org/t%2Feam",
    ] {
        value["dependencies"]["org/lib"]["registry"] = json!(bad);
        reject(&value);
    }
}

#[test]
fn validates_yank_ids_and_kind_specific_fields() {
    let mut value = json!({"schema-version":1,"kind":"yank","name":"next-direction/demo-core",
        "version":"0.1.0","id":"550e8400-e29b-41d4-a716-446655440000","reason":"broken"});
    parse(value.to_string().as_bytes()).expect("valid yank");
    value["id"] = json!("invalid");
    reject(&value);
    value["kind"] = json!("unyank");
    value["yank-id"] = json!("550e8400-e29b-41d4-a716-446655440000");
    reject(&value);
}

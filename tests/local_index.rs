use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::symlink;
use std::path::Path;

use depbolt::project::index::{LocalIndex, MetadataProvider, ReleaseSource};
use semver::Version;

const EXAMPLE: &str = include_str!("../docs/examples/index/demo-core.toml");

#[test]
fn reads_demo_core_without_opening_its_repository() {
    let directory = tempfile::tempdir().expect("create index");
    fs::write(directory.path().join("demo-core.toml"), EXAMPLE).expect("copy metadata only");
    let index = LocalIndex::open(directory.path()).expect("open index");
    let package = index.package("demo-core").expect("read release");
    let release = &package.versions[&Version::new(0, 1, 0)];

    let ReleaseSource::Git { git, commit } = &release.source else {
        panic!("expected Git-backed local release");
    };

    assert_eq!(git, "../../../demo-core");
    assert_eq!(commit.len(), 64);
    assert!(release.dependencies.is_empty());
}

#[test]
fn sorts_versions_and_keeps_requirements_on_the_declaring_release() {
    let directory = tempfile::tempdir().expect("create index");
    let input = format!(
        r#"{}
[versions.dependencies]
demo-common = "^1.2.0"

[[versions]]
version = "0.2.0"
git = "https://example.org/demo-core.git"
commit = "0123456789012345678901234567890123456789"
"#,
        EXAMPLE.replace("0.1.0", "0.10.0")
    );
    fs::write(directory.path().join("demo-core.toml"), input).expect("write releases");
    let index = LocalIndex::open(directory.path()).expect("open index");
    let package = index.package("demo-core").expect("read metadata");
    let versions: Vec<_> = package.versions.keys().map(Version::to_string).collect();
    assert_eq!(versions, ["0.2.0", "0.10.0"]);
    assert!(
        package.versions[&Version::new(0, 2, 0)]
            .dependencies
            .is_empty()
    );
    let requirement = &package.versions[&Version::new(0, 10, 0)].dependencies["demo-common"];
    assert!(requirement.matches(&Version::new(1, 3, 0)));
    assert!(!requirement.matches(&Version::new(2, 0, 0)));
}

#[test]
fn keeps_same_named_packages_in_separate_indexes() {
    let first = tempfile::tempdir().expect("first index");
    let second = tempfile::tempdir().expect("second index");
    fs::write(first.path().join("demo-core.toml"), EXAMPLE).expect("first metadata");
    let a = LocalIndex::open(first.path()).expect("first provider");
    let b = LocalIndex::open(second.path()).expect("second provider");
    let package = a.package("demo-core").expect("first package");
    assert_eq!(
        b.package("demo-core").unwrap_err().kind(),
        ErrorKind::NotFound
    );
    fs::write(second.path().join("demo-core.toml"), EXAMPLE).expect("second metadata");
    assert_ne!(package.id, b.package("demo-core").unwrap().id);
    let alias = LocalIndex::open(&first.path().join(".")).expect("same index");
    assert_eq!(package.id, alias.package("demo-core").unwrap().id);
}

#[test]
fn rejects_unsafe_names_and_non_regular_files() {
    let directory = tempfile::tempdir().expect("create index");
    let index = LocalIndex::open(directory.path()).expect("open index");

    for name in ["../other", "", "DemoCore", "demo--core", "/tmp/file"] {
        assert_eq!(
            index.package(name).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }

    let file = directory.path().join("demo-core.toml");
    symlink(Path::new("other.toml"), &file).expect("create link");
    assert_eq!(
        index.package("demo-core").unwrap_err().kind(),
        ErrorKind::InvalidData
    );
}

#[test]
fn rejects_bad_metadata_with_file_and_field_context() {
    let directory = tempfile::tempdir().expect("create index");
    let index = LocalIndex::open(directory.path()).expect("open index");
    let path = directory.path().join("demo-core.toml");
    let release = &EXAMPLE[EXAMPLE.find("[[versions]]").unwrap()..];

    for (input, field) in [
        (
            EXAMPLE.replace("schema-version = 1", "schema-version = 2"),
            "schema-version",
        ),
        (EXAMPLE.replace("demo-core", "other"), "name"),
        (EXAMPLE.replace(release, "versions = []"), "versions"),
        (format!("{EXAMPLE}{release}"), "versions[1].version"),
        (
            format!("{EXAMPLE}{}", release.replace("0.1.0", "0.2.0-rc.1+build")),
            "versions[1].version",
        ),
        (
            EXAMPLE.replace("../../../demo-core", "/absolute"),
            "versions[0].git",
        ),
        (EXAMPLE.replace("163b28b0", "bad"), "versions[0].commit"),
        (format!("{EXAMPLE}tag = 'moving'"), "versions[0].tag"),
        (
            format!("{EXAMPLE}dependencies.fmt = '*'"),
            "versions[0].dependencies.fmt",
        ),
        (
            format!("{EXAMPLE}dependencies.Bad = '1.0.0'"),
            "versions[0].dependencies.Bad",
        ),
    ] {
        fs::write(&path, input).expect("write invalid package");
        let error = index.package("demo-core").expect_err(field);
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        let message = error.to_string();
        assert!(
            message.contains("demo-core.toml") && message.contains(field),
            "{message}"
        );
    }
}

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use depbolt::registry::{LocalIndex, MetadataProvider};
use depbolt::resolver::{self, ResolutionError, VersionRequirement};
use semver::Version;

fn publish(directory: &Path, name: &str, releases: &[(&str, &str)]) {
    let mut input = format!("schema-version = 1\nname = '{name}'\n");

    for (version, dependencies) in releases {
        input.push_str(&format!(
            "[[versions]]\nversion = '{version}'\ngit = '../{name}'\ncommit = '{}'\n[versions.dependencies]\n{dependencies}\n",
            "a".repeat(40)
        ));
    }

    fs::write(directory.join(format!("{name}.toml")), input).expect("write index package");
}

fn diamond(directory: &Path, report_range: &str) -> LocalIndex {
    publish(
        directory,
        "demo-storage",
        &[("1.0.0", "demo-common = '^1.0.0'")],
    );
    publish(
        directory,
        "demo-report",
        &[("1.0.0", &format!("demo-common = '{report_range}'"))],
    );
    publish(
        directory,
        "demo-common",
        &[("1.3.0", ""), ("2.0.0", ""), ("1.2.0", ""), ("1.0.0", "")],
    );
    LocalIndex::open(directory).expect("open index")
}

fn direct() -> BTreeMap<String, VersionRequirement> {
    BTreeMap::from([
        (
            "demo-storage".into(),
            VersionRequirement::parse("1.0.0").unwrap(),
        ),
        (
            "demo-report".into(),
            VersionRequirement::parse(">=1.0.0, <2.0.0").unwrap(),
        ),
    ])
}

#[test]
fn selects_one_shared_release_deterministically() {
    let directory = tempfile::tempdir().unwrap();
    let index = diamond(directory.path(), "^1.2.0");
    let selected = resolver::resolve_versions(&index, &direct()).expect("compatible diamond");
    assert_eq!(selected.len(), 3);
    assert_eq!(
        selected[&index.package("demo-common").unwrap().id],
        Version::new(1, 3, 0)
    );
    assert_eq!(
        selected,
        resolver::resolve_versions(&index, &direct()).unwrap()
    );
}

#[test]
fn explains_both_incompatible_requirements() {
    let directory = tempfile::tempdir().unwrap();
    let index = diamond(directory.path(), "^2.0.0");
    let Err(ResolutionError::Conflict(report)) = resolver::resolve_versions(&index, &direct())
    else {
        panic!("expected incompatible major versions");
    };

    println!("{report}");
    assert_eq!(
        report,
        concat!(
            "demo-common\n\n",
            "  demo-report 1.0.0 requires ^2.0.0\n",
            "  demo-storage 1.0.0 requires ^1.0.0\n\n",
            "No available version satisfies all requirements."
        )
    );
}

#[test]
fn keeps_the_full_explanation_when_consumers_have_alternatives() {
    let directory = tempfile::tempdir().unwrap();
    let index = diamond(directory.path(), "^2.0.0");
    publish(
        directory.path(),
        "demo-report",
        &[
            ("1.0.0", "demo-common = '^2.0.0'"),
            ("1.1.0", "demo-common = '^3.0.0'"),
        ],
    );
    let Err(ResolutionError::Conflict(report)) = resolver::resolve_versions(&index, &direct())
    else {
        panic!("neither report release should work");
    };

    for part in [
        "demo-report",
        "demo-storage",
        "demo-common",
        ">=2.0.0",
        ">=3.0.0",
    ] {
        assert!(report.contains(part), "missing {part} in {report}");
    }

    assert!(!report.contains("the project 0.0.0"));
    assert!(!report.contains("the project is forbidden"));
}

#[test]
fn backtracks_from_the_newest_incompatible_report() {
    let directory = tempfile::tempdir().unwrap();
    let index = diamond(directory.path(), "^1.2.0");
    publish(
        directory.path(),
        "demo-report",
        &[
            ("1.0.0", "demo-common = '^1.2.0'"),
            ("1.1.0", "demo-common = '^2.0.0'"),
            ("2.0.0", "unread = '1.0.0'"),
        ],
    );
    let selected = resolver::resolve_versions(&index, &direct()).expect("older report works");
    assert_eq!(
        selected[&index.package("demo-report").unwrap().id],
        Version::new(1, 0, 0)
    );
    assert_eq!(
        selected[&index.package("demo-common").unwrap().id],
        Version::new(1, 3, 0)
    );
}

#[test]
fn missing_metadata_is_distinct_from_a_version_conflict() {
    let directory = tempfile::tempdir().unwrap();
    let index = LocalIndex::open(directory.path()).unwrap();
    assert!(
        resolver::resolve_versions(&index, &BTreeMap::new())
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        resolver::resolve_versions(&index, &direct()),
        Err(ResolutionError::Metadata(_))
    ));
}

#[test]
fn prereleases_need_consent_from_both_consumers() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let index = diamond(path, "^1.2.0-rc.1");
    publish(
        path,
        "demo-common",
        &[("1.2.0-rc.2", ""), ("1.3.0-beta", "")],
    );
    let id = index.package("demo-common").unwrap().id;

    // Storage still requests ^1.0.0, so report cannot opt in on its behalf.
    assert!(matches!(
        resolver::resolve_versions(&index, &direct()),
        Err(ResolutionError::Conflict(_))
    ));

    publish(
        path,
        "demo-storage",
        &[("1.0.0", "demo-common = '>=1.2.0-beta, <2.0.0'")],
    );
    let selected = resolver::resolve_versions(&index, &direct()).expect("shared release candidate");
    assert_eq!(selected[&id], Version::parse("1.2.0-rc.2").unwrap());

    publish(
        path,
        "demo-common",
        &[("1.2.0-rc.2", ""), ("1.2.0", ""), ("1.3.0-beta", "")],
    );
    let selected = resolver::resolve_versions(&index, &direct()).expect("shared stable version");
    assert_eq!(selected[&id], Version::new(1, 2, 0));
}

use depbolt::project::VersionRequirement;
use semver::Version;

#[test]
fn bare_versions_are_exact() {
    let exact = VersionRequirement::parse("1.2.3").expect("complete release version");
    assert!(exact.matches(&Version::new(1, 2, 3)));
    assert!(!exact.matches(&Version::new(1, 2, 4)));
}

#[test]
fn explicit_range_includes_only_the_lower_boundary() {
    let range = VersionRequirement::parse(">=1.2.3, <1.5.0").expect("bounded requirement");

    for input in [">=1.2.3,<1.5.0", ">=1.2.3,   <1.5.0"] {
        assert_eq!(VersionRequirement::parse(input).expect("spacing"), range);
    }

    assert!(!range.matches(&Version::new(1, 2, 2)));
    assert!(range.matches(&Version::new(1, 2, 3)));
    assert!(range.matches(&Version::new(1, 4, 9)));
    assert!(!range.matches(&Version::new(1, 5, 0)));
    assert!(!range.matches(&Version::parse("1.4.0-rc.1").expect("pre-release")));
}

#[test]
fn caret_requirements_respect_release_boundaries() {
    for (requirement, first, excluded) in [
        ("^1.2.0", (1, 2, 0), (2, 0, 0)),
        ("^0.2.3", (0, 2, 3), (0, 3, 0)),
        ("^0.0.3", (0, 0, 3), (0, 0, 4)),
        ("^0.0.0", (0, 0, 0), (0, 0, 1)),
    ] {
        let range = VersionRequirement::parse(requirement).expect("valid release requirement");
        let (major, minor, patch) = first;
        assert!(
            range.matches(&Version::new(major, minor, patch)),
            "{requirement}"
        );
        let (major, minor, patch) = excluded;
        assert!(
            !range.matches(&Version::new(major, minor, patch)),
            "{requirement}"
        );
    }
}

#[test]
fn demo_common_must_satisfy_both_consumers() {
    let storage = VersionRequirement::parse("^1.0.0").expect("storage requirement");
    let report = VersionRequirement::parse("^1.2.0").expect("report requirement");
    let incompatible_report = VersionRequirement::parse("^2.0.0").expect("report major upgrade");
    let candidates = [
        Version::new(1, 0, 0),
        Version::new(1, 1, 0),
        Version::new(1, 2, 0),
        Version::new(1, 3, 0),
        Version::new(2, 0, 0),
    ];
    let compatible: Vec<_> = candidates
        .iter()
        .filter(|version| storage.matches(version) && report.matches(version))
        .collect();
    assert_eq!(compatible, [&Version::new(1, 2, 0), &Version::new(1, 3, 0)]);
    assert!(
        !candidates
            .iter()
            .any(|version| storage.matches(version) && incompatible_report.matches(version))
    );
}

#[test]
fn rejects_unsupported_syntax_and_invalid_versions() {
    for input in [
        "",
        "=1.2.3",
        "~1.2.3",
        "1",
        "1.2",
        "1.2.*",
        "*",
        "^1.2",
        "^",
        "01.2.3",
        ">=1.2.3",
        "<1.5.0",
        ">1.2.3, <1.5.0",
        ">=1.2.3, <=1.5.0",
        "!=1.2.3",
        "1.2.3 || 2.0.0",
        ">=1.2.3, <2",
        ">=1.2.3, <2.0.0, <3.0.0",
        " 1.2.3",
        "^ 1.2.3",
        ">=1.2.3,\t<1.5.0",
        "1.2.3 ",
        "1.2.3-rc.01",
        "^1.2.3+build",
        ">=1.2.3, <2.0.0-beta.",
        "18446744073709551616.0.0",
    ] {
        let error = VersionRequirement::parse(input)
            .expect_err(input)
            .to_string();
        assert!(error.contains(&format!("{input:?}")), "{error}");
    }
}

#[test]
fn rejects_empty_and_reversed_ranges() {
    for input in [">=1.2.3, <1.2.3", ">=1.10.0, <1.9.0"] {
        let error = VersionRequirement::parse(input)
            .expect_err(input)
            .to_string();
        assert!(error.contains("upper bound must be greater"), "{error}");
    }
}

#[test]
fn stable_requirements_exclude_prereleases_and_build_metadata() {
    for input in ["1.2.3", "^1.2.3", ">=1.2.3, <1.5.0"] {
        let requirement = VersionRequirement::parse(input).expect("valid requirement");

        for candidate in ["1.2.3+build", "1.3.0-rc.1"] {
            let version = Version::parse(candidate).expect("valid candidate");
            assert!(
                !requirement.matches(&version),
                "{input} matched {candidate}"
            );
        }
    }
}

#[test]
fn prereleases_require_an_explicit_matching_version_triple() {
    for (input, allowed, excluded) in [
        ("1.2.3-rc.1", "1.2.3-rc.1", "1.2.3"),
        ("^1.2.3-rc.1", "1.2.3-rc.10", "1.2.4-beta"),
        ("^1.2.3-rc.1", "1.3.0", "1.2.3-beta"),
        ("^0.0.3-beta", "0.0.3", "0.0.4-alpha"),
        (">=1.2.3, <2.0.0-rc.1", "2.0.0-beta", "2.0.0-rc.1"),
        (">=1.2.3-beta, <1.2.3", "1.2.3-rc.1", "1.2.3"),
    ] {
        let requirement = VersionRequirement::parse(input).expect("valid requirement");
        assert_eq!(requirement.to_string(), input);
        assert!(
            requirement.matches(&Version::parse(allowed).unwrap()),
            "{input}"
        );
        assert!(
            !requirement.matches(&Version::parse(excluded).unwrap()),
            "{input}"
        );
    }
}

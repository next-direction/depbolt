use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use semver::Version;

use super::{
    BuildKind, Dependency, GitReference, MANIFEST_FILE_NAME, Manifest, ManifestError,
    ManifestProblem,
};

const EXAMPLE: &str = r#"
schema-version = 1

[package]
name = "hello-cpp"
version = "0.1.0"

[build]
kind = "executable"
cpp-standard = 20
"#;

#[test]
fn reads_package_metadata_from_a_valid_manifest() {
    let manifest = Manifest::parse(EXAMPLE).expect("valid manifest");
    assert_eq!(manifest.name, "hello-cpp");
    assert_eq!(manifest.version, Version::new(0, 1, 0));
    assert!(manifest.dependencies.is_empty());
}

#[test]
fn reads_build_metadata_for_each_package_kind() {
    let manifest = Manifest::parse(EXAMPLE).expect("valid legacy manifest");
    assert_eq!(
        manifest.build,
        BuildKind::Executable {
            target: "app".into()
        }
    );

    for (fields, expected) in [
        (
            "kind = 'library'",
            BuildKind::Library {
                linkage: vec![super::Linkage::Static],
            },
        ),
        (
            "kind = 'executable'\ntarget = 'demo-cli'",
            BuildKind::Executable {
                target: "demo-cli".into(),
            },
        ),
        (
            "kind = 'header-only'\ninclude-dir = 'single_include/library'",
            BuildKind::HeaderOnly {
                include_dir: "single_include/library".into(),
            },
        ),
        (
            "kind = 'header-only'\ninclude-dir = '.'",
            BuildKind::HeaderOnly {
                include_dir: ".".into(),
            },
        ),
        (
            "kind = 'cmake-library'\ncmake-package = 'DemoCore'\ntarget = 'DemoCore::demo-core'",
            BuildKind::CmakeLibrary {
                linkage: vec![super::Linkage::Static],
                cmake_package: "DemoCore".into(),
                target: "DemoCore::demo-core".into(),
                cmake_options: BTreeMap::new(),
            },
        ),
    ] {
        let input = EXAMPLE.replace("kind = \"executable\"", fields);
        let manifest = Manifest::parse(&input).expect("valid build metadata");
        assert_eq!(manifest.build, expected);
    }
}

#[test]
fn rejects_invalid_or_incompatible_build_fields() {
    for (fields, expected_field) in [
        (
            "kind = 'library'\ncmake-package = 'MyCore'",
            "build.cmake-package",
        ),
        ("kind = 'library'\nlinkage = []", "build.linkage"),
        ("kind = 'executable'\ntarget = 'App::app'", "build.target"),
        ("kind = 'executable'\ntarget = 1", "build.target"),
        ("kind = 'executable'\ntarget = '--help'", "build.target"),
        (
            "kind = 'executable'\ninclude-dir = 'include'",
            "build.include-dir",
        ),
        ("kind = 'header-only'", "build.include-dir"),
        (
            "kind = 'header-only'\ninclude-dir = '/include'",
            "build.include-dir",
        ),
        (
            "kind = 'header-only'\ninclude-dir = 'include/../other'",
            "build.include-dir",
        ),
        (
            "kind = 'header-only'\ninclude-dir = 'include//other'",
            "build.include-dir",
        ),
        (
            "kind = 'header-only'\ninclude-dir = 'include'\ntarget = 'app'",
            "build.target",
        ),
        (
            "kind = 'cmake-library'\ntarget = 'Core::core'",
            "build.cmake-package",
        ),
        (
            "kind = 'cmake-library'\ncmake-package = 'Core'",
            "build.target",
        ),
        (
            "kind = 'cmake-library'\ncmake-package = 'Core'\ntarget = 'Core::'",
            "build.target",
        ),
        (
            "kind = 'cmake-library'\ncmake-package = 'Core;Other'\ntarget = 'core'",
            "build.cmake-package",
        ),
    ] {
        let input = EXAMPLE.replace("kind = \"executable\"", fields);
        let problem = Manifest::parse(&input).expect_err("invalid build metadata");

        let ManifestProblem::Field(error) = problem else {
            panic!("expected a field error for {fields}, got {problem:?}");
        };

        assert!(
            error.to_string().starts_with(&format!("{expected_field}:")),
            "{fields}: {error}"
        );
    }
}

#[test]
fn validates_external_adapters_and_cmake_options() {
    let adapter = r#"
[adapters.external]
kind = "cmake-library"
cpp-standard = 20
cmake-package = "External"
target = "External::external"

[adapters.external.cmake-options]
EXTERNAL_TEST = false
"#;
    let input = format!("{EXAMPLE}{adapter}");
    let manifest = Manifest::parse(&input).expect("valid adapter");
    assert_eq!(
        manifest.adapters["external"],
        BuildKind::CmakeLibrary {
            linkage: vec![super::Linkage::Static],
            cmake_package: "External".into(),
            target: "External::external".into(),
            cmake_options: BTreeMap::from([("EXTERNAL_TEST".into(), false)]),
        }
    );

    for (invalid, field) in [
            (adapter.replace("EXTERNAL_TEST", "CMAKE_INSTALL_PREFIX"), "adapters.external.cmake-options.CMAKE_INSTALL_PREFIX"),
            (adapter.replace("EXTERNAL_TEST", "BUILD_SHARED_LIBS"), "adapters.external.cmake-options.BUILD_SHARED_LIBS"),
            (adapter.replace("EXTERNAL_TEST", "DEPBOLT_PREFIX_0"), "adapters.external.cmake-options.DEPBOLT_PREFIX_0"),
            (adapter.replace("EXTERNAL_TEST", "'BAD:BOOL'"), "adapters.external.cmake-options.BAD:BOOL"),
            (adapter.replace("false", "'OFF'"), "adapters.external.cmake-options.EXTERNAL_TEST"),
            (adapter.replace("External::external", "External::"), "adapters.external.target"),
            ("\n[adapters.external]\nkind = 'executable'\ncpp-standard = 20\n".into(), "adapters.external.kind"),
            ("\n[adapters.external]\nkind = 'header-only'\ncpp-standard = 20\ninclude-dir = '../include'\n".into(), "adapters.external.include-dir"),
        ] {
            let error = Manifest::parse_at(Path::new("depbolt.toml"), &format!("{EXAMPLE}{invalid}"))
                .expect_err("invalid adapter");
            assert!(error.to_string().contains(field), "{error}");
        }
}

#[test]
fn reads_direct_git_dependencies() {
    let sha1 = "a".repeat(40);
    let sha256 = "b".repeat(64);
    let git = "https://example.org/cpp/source.git";
    let input = format!(
        r#"{EXAMPLE}
[dependencies]
tagged = {{ git = "{git}", tag = "v0.1.0" }}
branched = {{ git = "{git}", branch = "release/1" }}
sha-one = {{ git = "{git}", commit = "{sha1}" }}
sha-two = {{ git = "{git}", commit = "{sha256}" }}
"#,
    );
    let manifest = Manifest::parse(&input).expect("valid dependencies");

    for (name, reference) in [
        ("tagged", GitReference::Tag("v0.1.0".into())),
        ("branched", GitReference::Branch("release/1".into())),
        ("sha-one", GitReference::Commit(sha1)),
        ("sha-two", GitReference::Commit(sha256)),
    ] {
        let Dependency::Git(dependency) = &manifest.dependencies[name] else {
            panic!("expected Git dependency")
        };

        assert_eq!(dependency.git, git);
        assert_eq!(dependency.reference, reference);
    }

    assert_eq!(manifest.dependencies.len(), 4);
}

#[test]
fn reports_invalid_dependency_fields() {
    for (entry, expected_field) in [
        (r#"demo = "1.0""#, "dependencies.demo"),
        (
            r#"Wrong = { git = "example", tag = "v1" }"#,
            "dependencies.Wrong",
        ),
        (r#"demo = { tag = "v1" }"#, "dependencies.demo.git"),
        (
            r#"demo = { git = " " , tag = "v1" }"#,
            "dependencies.demo.git",
        ),
        (r#"demo = { git = "example" }"#, "dependencies.demo"),
        (
            r#"demo = { git = "example", tag = "v1", branch = "main" }"#,
            "dependencies.demo",
        ),
        (
            r#"demo = { git = "example", rev = "v1" }"#,
            "dependencies.demo.rev",
        ),
        (
            r#"demo = { git = "example", tag = 1 }"#,
            "dependencies.demo.tag",
        ),
        (
            r#"demo = { git = "example", branch = " " }"#,
            "dependencies.demo.branch",
        ),
        (
            r#"demo = { git = "example", commit = "abc123" }"#,
            "dependencies.demo.commit",
        ),
    ] {
        let input = format!("{EXAMPLE}\n[dependencies]\n{entry}\n");
        let problem = Manifest::parse(&input).expect_err("invalid dependency");

        let ManifestProblem::Field(error) = problem else {
            panic!("expected field error for {entry}, got {problem:?}");
        };

        assert!(
            error.to_string().starts_with(&format!("{expected_field}:")),
            "{entry}: {error}"
        );
    }
}

#[test]
fn reports_invalid_fields_by_path() {
    let cases = [
        (
            "schema-version = 1",
            "schema-version = 2",
            "schema-version",
            "only version 1",
        ),
        (
            "name = \"hello-cpp\"",
            "",
            "package.name",
            "missing required field",
        ),
        (
            "name = \"hello-cpp\"",
            "name = \"hello--cpp\"",
            "package.name",
            "lowercase ASCII name",
        ),
        (
            "0.1.0",
            "0.1",
            "package.version",
            "expected a SemVer version",
        ),
        (
            "0.1.0",
            "^1.2.0",
            "package.version",
            "expected a SemVer version",
        ),
        ("executable", "unknown", "build.kind", "expected executable"),
        (
            "cpp-standard = 20",
            "cpp-standard = \"20\"",
            "build.cpp-standard",
            "expected an integer",
        ),
        (
            "cpp-standard = 20",
            "cpp-standard = 17",
            "build.cpp-standard",
            "only C++20",
        ),
        (
            "cpp-standard = 20",
            "cpp-standard = 20\ncpp-standrad = 20",
            "build.cpp-standrad",
            "unknown field",
        ),
    ];

    for (original, replacement, field, reason) in cases {
        let input = EXAMPLE.replacen(original, replacement, 1);
        let problem = Manifest::parse(&input).expect_err("invalid manifest");
        let error = ManifestError {
            path: PathBuf::from("sample").join(MANIFEST_FILE_NAME),
            problem,
        };

        let message = error.to_string();
        assert!(
            message.starts_with(&format!("sample/depbolt.toml: {field}: ")),
            "{message}"
        );
        assert!(message.contains(reason), "{message}");
    }
}

#[test]
fn locates_invalid_toml_syntax() {
    let input = EXAMPLE.replacen("[build]", "[build", 1);
    let problem = Manifest::parse(&input).expect_err("malformed TOML");
    assert!(matches!(problem, ManifestProblem::Syntax(_)));
    let message = ManifestError {
        path: PathBuf::from(MANIFEST_FILE_NAME),
        problem,
    }
    .to_string();
    assert!(message.contains("line 8, column 7"), "{message}");
}

#[test]
fn reports_the_path_when_the_manifest_cannot_be_read() {
    let project_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let error = Manifest::read(&project_dir).expect_err("a file cannot be a project directory");
    assert!(
        error
            .to_string()
            .contains("Cargo.toml/depbolt.toml: could not read manifest")
    );
}

#[test]
fn interface_adapters_require_unique_edges_and_no_linkage() {
    let source = format!(
        "{EXAMPLE}\n[adapters.api]\nkind = 'cmake-interface'\ncpp-standard = 20\ncmake-package = 'Api'\ntarget = 'Api::api'\n"
    );
    let manifest = Manifest::parse(&(source.clone() + "dependencies = ['core']")).unwrap();
    assert_eq!(manifest.adapter_dependencies["api"], ["core"]);

    for field in [
        "dependencies = ['api']",
        "dependencies = ['core', 'core']",
        "dependencies = 'core'",
        "dependencies = ['../core']",
        "linkage = ['static']",
        "include-dir = 'include'",
    ] {
        assert!(
            Manifest::parse(&(source.clone() + field)).is_err(),
            "{field}"
        );
    }
}

#[test]
fn package_links_require_public_https_urls() {
    for field in ["repository", "homepage"] {
        let input =
            |link: &str| EXAMPLE.replace("[build]", &format!("{field} = '{link}'\n[build]"));
        Manifest::parse(&input("https://example.org/project")).expect("public project link");

        for link in [
            "http://example.org",
            "https://",
            "https:///path",
            "https://user@example.org",
            "https://example.org/?token=test",
            "https://example.org#fragment",
            "relative",
            "https://example.org/a b",
        ] {
            assert!(Manifest::parse(&input(link)).is_err(), "{field} {link}");
        }
    }
}

#[test]
fn test_dependencies_require_library_roots_and_unambiguous_sources() {
    let library = EXAMPLE.replace("executable", "library");
    let valid = "[dev-dependencies]\n'depbolt/catch2' = '^3.8.1'";
    assert!(Manifest::parse(&format!("{EXAMPLE}{valid}")).is_err());
    let manifest = Manifest::parse(&format!("{library}{valid}")).unwrap();
    assert!(manifest.dependencies.is_empty());
    assert!(manifest.dev_dependencies.contains_key("depbolt/catch2"));

    for entry in [
        "[dev-dependencies]\ninvalid = 42",
        "[dev-dependencies]\ninvalid = '1.0.0'",
        "[dev-dependencies]\n'demo/test' = { version = '1.0.0', optional = true }",
        "[dev-dependencies]\n'demo/test' = { version = '1.0.0', registry = 'https://example.org/dev' }",
        "[dev-dependencies]\n'demo/test' = '1.0.0'\n[target.linux-aarch64.dependencies]\n'demo/test' = '1.0.0'",
    ] {
        assert!(
            Manifest::parse(&format!("{library}{entry}")).is_err(),
            "{entry}"
        );
    }
}

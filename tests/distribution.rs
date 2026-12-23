use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

use depbolt::registry::{distribution, event};
use sha2::{Digest, Sha256};

const LIB: &str = r#"
schema-version = 1

[package]
name = "vendor/codec"
version = "1.2.0"
license = "MIT"
description = "Codec"

[build]
kind = "header-only"
include-dir = "include"
cpp-standard = 20

[distribution]
include = ["include/"]
"#;

fn run(root: &Path, args: &[&str], success: bool) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_depbolt"))
        .current_dir(root)
        .env("XDG_CACHE_HOME", root.join("cache"))
        .args(args)
        .output()
        .unwrap();
    let message = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.success(), success, "{args:?}: {message}");
    message
}

fn library(root: &Path, text: &str) {
    fs::create_dir_all(root.join("include")).unwrap();
    fs::write(root.join("include/codec.hpp"), "// header\n").unwrap();
    fs::write(root.join("depbolt.toml"), text).unwrap();
}

#[test]
fn preview_matches_release_and_verifies_inactive_metadata() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    library(
        root,
        &format!(
            "{LIB}\n[dependencies]\n'other/base' = '^1.0.0'\n[target.linux-aarch64.dependencies]\n'other/arm' = '2.0.0'"
        ),
    );
    fs::create_dir(root.join(".depbolt")).unwrap();
    fs::write(
        root.join(".depbolt/config.toml"),
        "[overrides.'other/base']\npath='../local'",
    )
    .unwrap();
    fs::write(root.join("depbolt.lock"), "not a dependency input").unwrap();
    let path = root.join(".depbolt/packages/vendor/codec-1.2.0.tar.gz");
    let preview = run(root, &["package", "--dry-run"], true);
    assert!(!path.exists());
    assert!(preview.contains("linux-aarch64 requires other/arm"));
    run(root, &["package"], true);
    let bytes = fs::read(&path).unwrap();
    let digest = format!("sha256:{:x}", Sha256::digest(&bytes));
    assert!(preview.contains(&digest));
    fs::write(root.join(".depbolt/config.toml"), "invalid").unwrap();
    run(root, &["package"], true);
    assert_eq!(fs::read(&path).unwrap(), bytes);
    let config = r#"{"schema-version":1,"kind":"release","name":"vendor/codec","version":"1.2.0","license":"MIT","description":"Codec","dependencies":{"other/base":{"version":"^1.0.0"}},"target":{"linux-aarch64":{"dependencies":{"other/arm":{"version":"2.0.0"}}}}}"#;
    let read = |s: &str| event::read(&"vendor/codec".parse().unwrap(), s.as_bytes()).unwrap();
    let verified = distribution::extract(&bytes, &digest, &read(config)).unwrap();
    assert!(!verified.path().join(".depbolt").exists());
    assert!(!verified.path().join("depbolt.lock").exists());
    assert!(distribution::extract(&bytes, "wrong", &read(config)).is_err());

    for changed in [
        config.replace("2.0.0", "2.1.0"),
        config.replace("MIT", "Apache-2.0"),
    ] {
        assert!(distribution::extract(&bytes, &digest, &read(&changed)).is_err());
    }

    symlink("../depbolt.lock", root.join("include/link")).unwrap();
    run(root, &["package"], false);
    assert_eq!(fs::read(path).unwrap(), bytes);
}

#[test]
fn invalid_selections_and_local_sources_are_not_releasable() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    for bad in [
        LIB.replace("include/", "../"),
        LIB.replace("include/", ".depbolt/"),
        LIB.replace("include/", "missing"),
        LIB.replace("include/", "include/\", \"include/codec.hpp"),
        LIB.replace("MIT", "LicenseRef-Private"),
        format!("{LIB}\n[dependencies]\nlocal = {{path='../local'}}"),
        format!("{LIB}\n[dependencies]\n'other/base' = {{registry='team',version='1.0.0'}}"),
    ] {
        library(root, &bad);
        run(root, &["package"], false);
        assert!(!root.join(".depbolt/packages").exists());
    }
}

#[test]
fn development_override_requires_exact_identity_and_compatible_version() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let lib = root.join("lib");
    library(&lib, LIB);
    fs::write(
        root.join("depbolt.toml"),
        format!(
            "{}\n[dependencies]\n'vendor/codec' = '^1.0.0'",
            LIB.replace("vendor/codec", "vendor/app")
        ),
    )
    .unwrap();
    fs::create_dir(root.join(".depbolt")).unwrap();
    let settings = root.join(".depbolt/config.toml");
    fs::write(&settings, "[overrides.'vendor/codec']\npath='lib'").unwrap();
    run(root, &["update", "--offline"], true);
    run(root, &["fetch", "--offline"], true);
    let lock = root.join("depbolt.lock");
    let original = fs::read_to_string(&lock).unwrap();
    assert!(original.contains("schema-version = 8"));
    assert!(original.contains("version = \"^1.0.0\""));

    for bad in [
        LIB.replace("1.2.0", "2.0.0"),
        LIB.replace("vendor/codec", "other/codec"),
    ] {
        library(&lib, &bad);
        run(root, &["fetch", "--offline"], false);
        run(root, &["update", "--offline"], false);
        assert_eq!(fs::read_to_string(&lock).unwrap(), original);
    }

    library(&lib, LIB);
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .current_dir(&lib)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q", "--object-format=sha256"]);
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "-c",
        "core.hooksPath=/dev/null",
        "commit",
        "-qm",
        "fixture",
    ]);
    let id = git(&["rev-parse", "HEAD"]);
    fs::write(
        &settings,
        format!("[overrides.'vendor/codec']\ngit='lib'\ncommit='{id}'"),
    )
    .unwrap();
    run(root, &["fetch", "--offline"], false);
    run(root, &["update", "--offline"], true);
    assert!(fs::read_to_string(&lock).unwrap().contains(&id));
    library(&lib, &LIB.replace("1.2.0", "3.0.0"));
    run(root, &["fetch", "--offline"], true);
    fs::write(
        &settings,
        "[overrides.'vendor/codec']\ngit='lib'\nbranch='main'",
    )
    .unwrap();
    run(root, &["fetch", "--offline"], false);
}

#[test]
fn explicit_release_origin_needs_local_authorization_before_resolution() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    library(
        root,
        &format!(
            "{LIB}\n[dependencies]\n'other/base' = {{ registry = 'https://example.org/team', version = '1.0.0' }}"
        ),
    );
    run(root, &["package", "--dry-run"], true);
    let error = run(root, &["update", "--offline"], false);
    assert!(error.contains("unknown registry"), "{error}");
}

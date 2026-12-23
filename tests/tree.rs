use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const DIRECT: &str = "report = { version = '^1.0.0', registry = 'local' }
editor = { version = '^1.0.0', registry = 'local' }";

fn manifest(root: &Path, dependencies: &str) {
    fs::write(
        root.join("depbolt.toml"),
        format!(
            "schema-version = 1\n[package]\nname = 'app'\nversion = '0.1.0'\n\
             [build]\nkind = 'executable'\ncpp-standard = 20\n[dependencies]\n{dependencies}\n"
        ),
    )
    .unwrap();
}

fn tree(root: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_depbolt"))
        .current_dir(root)
        .env_clear()
        .env("PATH", "")
        .arg("tree")
        .output()
        .unwrap()
}

fn assert_error(root: &Path, message: &str) {
    let output = tree(root);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains(message), "{error}");
}

#[test]
fn expands_shared_registry_packages_once_without_sources_or_cache() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    manifest(root, DIRECT);
    let config = root.join(".depbolt/config.toml");
    fs::create_dir(root.join(".depbolt")).unwrap();
    fs::write(&config, "[registries.local]\npath = 'index'").unwrap();

    let mut lock = format!("schema-version = 4\n[dependencies]\n{DIRECT}\n");

    for (name, version, requirements) in [
        ("report", "1.1.0", "core = '^1.1.0'"),
        ("editor", "1.0.0", "core = '>=1.0.0, <1.3.0'"),
        ("core", "1.2.0", "util = '1.0.0'"),
        ("util", "1.0.0", ""),
    ] {
        use std::fmt::Write;

        writeln!(
            lock,
            "[packages.{name}]\nindex = 'index'\nversion = '{version}'\ngit = 'repos/{name}'\n\
             resolved-commit = '0123456789012345678901234567890123456789'\n\
             dependencies = {{ {requirements} }}"
        )
        .unwrap();
    }

    let path = root.join("depbolt.lock");
    fs::write(&path, &lock).unwrap();
    let output = tree(&root.join(".depbolt"));
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty());
    assert_eq!(
        output.stdout,
        b"app v0.1.0
  editor v1.0.0
    core v1.2.0
      util v1.0.0
  report v1.1.0
    core v1.2.0 (*)
"
    );

    fs::write(config, "[registries.local]\npath = 'other'").unwrap();
    assert_error(root, "differs from depbolt.lock");
    assert_eq!(fs::read_to_string(path).unwrap(), lock);
}

#[test]
fn requires_a_matching_lockfile_only_when_needed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    manifest(root, "");
    let output = tree(root);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"app v0.1.0\n");

    manifest(root, "core = { path = 'core' }");
    assert_error(root, "is missing");
    let path = root.join("depbolt.lock");
    fs::write(&path, "invalid").unwrap();
    assert_error(root, "depbolt.lock");
    fs::write(&path, "schema-version = 1\n[dependencies]\n").unwrap();
    assert_error(root, "does not match the manifest");
}

#[test]
fn shows_democli_git_commits_and_paths_from_schema_three() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let commit = "0123456789012345678901234567890123456789";
    let direct = "demo-storage = { path = 'demo-storage' }";
    manifest(root, direct);
    fs::write(
        root.join("depbolt.lock"),
        format!(
            "schema-version = 3\n[dependencies]\n{direct}\n\
             [packages.demo-storage]\npath = 'demo-storage'\ndependencies = ['json']\n\
             [packages.json]\ngit = 'https://example.org/json.git'\n\
             resolved-commit = '{commit}'\ndependencies = []\n"
        ),
    )
    .unwrap();
    let output = tree(root);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("app v0.1.0\n  demo-storage (path demo-storage)\n    json (git {commit})\n")
    );
}

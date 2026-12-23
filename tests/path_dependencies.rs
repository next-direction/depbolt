use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

use depbolt::lockfile::Lockfile;
use depbolt::manifest::{Dependency, Manifest};
use depbolt::project::{self, LockedSourceAccess, PackageSource};

fn package(root: &Path, name: &str, requirements: &str) {
    fs::create_dir_all(root).unwrap();
    fs::write(
        root.join("depbolt.toml"),
        format!(
            "schema-version = 1\n[package]\nname = '{name}'\nversion = '0.1.0'\n\n\
             [build]\nkind = 'executable'\ncpp-standard = 20\n\n[dependencies]\n{requirements}\n"
        ),
    )
    .unwrap();
}

fn cli(root: &Path, cache_home: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_depbolt"))
        .current_dir(root)
        .env("XDG_CACHE_HOME", cache_home)
        .args(args)
        .output()
        .unwrap()
}

fn success(output: std::process::Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(root)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgSign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[test]
fn path_dependency_is_live_and_survives_moving_the_project_tree() {
    let scratch = tempfile::tempdir().unwrap();
    let workspace = scratch.path().join("workspace");
    let app = workspace.join("app");
    let core = workspace.join("core");
    let cache_home = scratch.path().join("cache-home");
    let cache = cache_home.join("depbolt");
    package(&app, "app", "");
    fs::create_dir(&core).unwrap();
    fs::write(core.join("version.txt"), "first").unwrap();

    success(cli(
        &app,
        &cache_home,
        &["add", "core", "--path", ".././core"],
    ));
    assert_eq!(
        Manifest::read(&app).unwrap().dependencies["core"],
        Dependency::Path(".././core".into())
    );
    success(cli(&app, &cache_home, &["update"]));
    let original = fs::read_to_string(app.join("depbolt.lock")).unwrap();
    assert_eq!(
        original,
        "schema-version = 3\n\n[dependencies.core]\npath = \".././core\"\n\n[packages.core]\npath = \"../core\"\ndependencies = []\n"
    );
    assert!(!cache.exists());

    fs::write(core.join("version.txt"), "second").unwrap();
    let moved = scratch.path().join("moved");
    fs::rename(&workspace, &moved).unwrap();
    let app = moved.join("app");
    let locked = project::locked_sources(&app, &cache, LockedSourceAccess::Offline).unwrap();
    assert_eq!(locked["core"].source, PackageSource::Path("../core".into()));
    assert_eq!(locked["core"].directory, moved.join("core"));
    assert_eq!(
        fs::read_to_string(locked["core"].directory.join("version.txt")).unwrap(),
        "second"
    );
    assert_eq!(
        fs::read_to_string(app.join("depbolt.lock")).unwrap(),
        original
    );
    success(cli(&app, &cache_home, &["update"]));
    assert_eq!(
        fs::read_to_string(app.join("depbolt.lock")).unwrap(),
        original
    );
    assert!(!cache.exists());

    success(cli(&app, &cache_home, &["remove", "core"]));
    success(cli(&app, &cache_home, &["update"]));
    assert_eq!(Lockfile::read(&app).unwrap().unwrap().schema_version(), 2);
}

#[test]
fn path_graph_reuses_shared_nodes_and_checks_changed_metadata() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let app = root.join("app");
    let cache = root.join("cache");
    let core = root.join("libs/core");
    let storage = root.join("libs/storage");
    let utils = root.join("libs/utils");
    let git_lib = root.join("git-lib");
    fs::create_dir(&git_lib).unwrap();
    git(
        &git_lib,
        &["init", "-q", "-b", "main", "--object-format=sha256"],
    );
    git(
        &git_lib,
        &["commit", "-q", "--allow-empty", "-m", "version one"],
    );
    let commit = git(&git_lib, &["rev-parse", "HEAD"]);

    package(
        &app,
        "app",
        "core = { path = '../libs/core' }\nstorage = { path = '../libs/storage' }",
    );
    package(&core, "core", "utils = { path = '../utils' }");
    package(
        &storage,
        "storage",
        &format!(
            "utils = {{ path = '.././utils' }}\ngit-lib = {{ git = '../../git-lib', commit = '{commit}' }}"
        ),
    );
    fs::create_dir(&utils).unwrap();
    project::update_local_lockfile(&app, &cache).unwrap();
    let original = fs::read_to_string(app.join("depbolt.lock")).unwrap();
    let lock = Lockfile::read(&app).unwrap().unwrap();
    assert_eq!(lock.schema_version(), 3);
    assert_eq!(lock.packages().len(), 4);
    assert_eq!(lock.packages()["core"].dependencies, ["utils"]);
    assert_eq!(
        lock.packages()["storage"].dependencies,
        ["git-lib", "utils"]
    );
    assert_eq!(
        lock.packages()["utils"].source,
        PackageSource::Path("../libs/utils".into())
    );
    assert_eq!(
        lock.packages()["git-lib"].source.commit(),
        Some(commit.as_str())
    );

    let locked = project::locked_sources(&app, &cache, LockedSourceAccess::Offline).unwrap();
    assert_eq!(locked["utils"].directory, utils);
    assert_eq!(locked["git-lib"].source.commit(), Some(commit.as_str()));
    let empty = root.join("empty-cache");
    let error = project::locked_sources(&app, &empty, LockedSourceAccess::Offline).unwrap_err();
    assert!(error.to_string().contains("offline"));
    assert!(!empty.exists());

    // Keep the child name and change its source: this still requires a new lockfile.
    fs::create_dir(root.join("libs/other")).unwrap();
    package(&core, "core", "utils = { path = '../other' }");
    let error = project::locked_sources(&app, &cache, LockedSourceAccess::Offline).unwrap_err();
    assert!(matches!(
        error,
        project::LockedSourceError::GraphMismatch { .. }
    ));
    let error = project::update_local_lockfile(&app, &cache).unwrap_err();
    assert!(error.to_string().contains("name conflict"));
    assert_eq!(
        fs::read_to_string(app.join("depbolt.lock")).unwrap(),
        original
    );
}

#[test]
fn path_cycles_and_invalid_targets_preserve_the_old_lockfile() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let app = root.join("app");
    let core = root.join("core");
    let cache = root.join("cache");
    package(&app, "app", "core = { path = '../core' }");
    package(&core, "core", "");
    project::update_local_lockfile(&app, &cache).unwrap();
    let original = fs::read(app.join("depbolt.lock")).unwrap();

    package(&core, "core", "child = { path = '../child' }");
    package(&root.join("child"), "child", "core = { path = '../core' }");
    let error = project::update_local_lockfile(&app, &cache).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("dependency cycle: core -> child -> core")
    );
    assert_eq!(fs::read(app.join("depbolt.lock")).unwrap(), original);

    package(&core, "wrong-name", "");
    assert!(
        project::update_local_lockfile(&app, &cache)
            .unwrap_err()
            .to_string()
            .contains("package.name")
    );
    fs::rename(&core, root.join("moved-core")).unwrap();
    for mode in [LockedSourceAccess::Offline, LockedSourceAccess::AllowFetch] {
        let error = project::locked_sources(&app, &cache, mode).unwrap_err();
        assert!(error.to_string().contains("path dependency"));
    }
    assert!(project::update_local_lockfile(&app, &cache).is_err());
    symlink(root.join("moved-core"), &core).unwrap();
    assert!(
        project::update_local_lockfile(&app, &cache)
            .unwrap_err()
            .to_string()
            .contains("symbolic links")
    );
    assert_eq!(fs::read(app.join("depbolt.lock")).unwrap(), original);
    assert!(!cache.exists());
}

#[test]
fn path_and_git_requests_cannot_be_mixed_in_one_entry() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    for requirement in [
        "core = { path = '/absolute' }",
        "core = { path = 'https://example.invalid/core' }",
        "core = { path = '' }",
        "core = { path = '../core', git = '../core', tag = 'v1' }",
        "core = { path = '../core', commit = 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa' }",
    ] {
        package(root, "app", requirement);
        assert!(Manifest::read(root).is_err(), "{requirement}");
    }
    package(root, "app", "");
    let original = fs::read(root.join("depbolt.toml")).unwrap();
    let output = cli(
        root,
        root,
        &["add", "core", "--path", "../core", "--tag", "v1"],
    );
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(fs::read(root.join("depbolt.toml")).unwrap(), original);
}

#[test]
fn path_aliases_root_selection_and_moving_transitive_refs_are_rejected() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let app = root.join("app");
    let core = root.join("core");
    let cache = root.join("cache");
    fs::create_dir(&core).unwrap();

    for (requirements, expected) in [
        (
            "one = { path = '../core' }\ntwo = { path = '.././core' }",
            "alias conflict",
        ),
        ("other = { path = '.' }", "cannot select the project root"),
    ] {
        package(&app, "app", requirements);
        let error = project::update_local_lockfile(&app, &cache).unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
    }

    package(&app, "app", "core = { path = '../core' }");
    package(
        &core,
        "core",
        "git-lib = { git = '../git-lib', tag = 'v1' }",
    );
    let error = project::update_local_lockfile(&app, &cache).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("expected an exact commit requirement")
    );
    assert!(!app.join("depbolt.lock").exists());
    assert!(!cache.exists());
}

#[test]
fn schema_three_rejects_malformed_path_graphs() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let version = "schema-version = 3\n[dependencies.core]\npath = '../core'\n[packages.core]\npath = '../core'\ndependencies = []\n";
    let lockfile = root.join("depbolt.lock");
    for invalid in [
        version.replace("schema-version = 3", "schema-version = 2"),
        version.replace(
            "dependencies = []",
            "dependencies = []\nresolved-commit = 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'",
        ),
        version.replace("path = '../core'", "path = '/absolute'"),
        version.replace(
            "[packages.core]\npath = '../core'",
            "[packages.core]\npath = '.././core'",
        ),
        version.replace(
            "[packages.core]\npath = '../core'",
            "[packages.core]\npath = '../elsewhere'",
        ),
        version.replace("dependencies = []", "dependencies = ['core']"),
    ] {
        fs::write(&lockfile, &invalid).unwrap();
        assert!(Lockfile::read(root).is_err(), "{invalid}");
    }
}

#[test]
fn git_packages_cannot_declare_path_dependencies() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let app = root.join("app");
    let core = root.join("core");
    package(&app, "app", "core = { git = '../core', branch = 'main' }");
    package(&core, "core", "child = { path = '../child' }");
    git(&core, &["init", "-q", "-b", "main"]);
    git(&core, &["add", "depbolt.toml"]);
    git(&core, &["commit", "-q", "-m", "path dependency"]);
    let error = project::update_local_lockfile(&app, &root.join("cache")).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("a Git package may not require a path dependency")
    );
    assert!(!app.join("depbolt.lock").exists());
}

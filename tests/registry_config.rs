use std::fs;
use std::path::Path;
use std::process::Command;

use depbolt::lockfile::Lockfile;
use depbolt::project::LockedSourceAccess;

use depbolt::project;
use depbolt::resolver::ResolutionError;
use semver::Version;

const REQUEST: &str = "demo-core = { version = '^0.1.0', registry = 'local' }";
const CONFIG: &str = "[registries.local]\npath = '../package-index'\n";
const RELEASE: &str = include_str!("../docs/examples/index/demo-core.toml");

fn manifest(root: &Path, dependencies: &str) {
    fs::create_dir_all(root).unwrap();
    fs::write(
        root.join("depbolt.toml"),
        format!(
            "schema-version = 1\n[package]\nname = 'demo-cli'\nversion = '0.1.0'\n\
         [build]\nkind = 'executable'\ncpp-standard = 20\n[dependencies]\n{dependencies}\n"
        ),
    )
    .unwrap();
}

#[test]
fn selects_from_project_relative_index_without_fetching_sources() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("app");
    let index = dir.path().join("package-index");
    manifest(&root, REQUEST);
    fs::create_dir(&index).unwrap();
    fs::write(index.join("demo-core.toml"), RELEASE).unwrap();
    fs::create_dir(root.join(".depbolt")).unwrap();
    fs::write(root.join(".depbolt/config.toml"), CONFIG).unwrap();
    let project = project::find_project(&root.join(".depbolt")).unwrap();
    let selected = project.resolve_registry_versions().unwrap();
    assert_eq!(selected.len(), 1);
    let (id, version) = selected.first_key_value().unwrap();
    assert_eq!(id.name, "demo-core");
    assert_eq!(*version, Version::new(0, 1, 0));
    assert!(!root.join("depbolt.lock").exists());

    let lock = root.join("depbolt.lock");
    let original = "schema-version = 1\n[dependencies]\n";
    fs::write(&lock, original).unwrap();
    let error = project::update_local_lockfile(&root, &dir.path().join("cache")).unwrap_err();
    assert!(error.to_string().contains("demo-core"), "{error}");
    assert_eq!(fs::read_to_string(lock).unwrap(), original);
}

#[test]
fn aliases_of_one_index_cannot_select_incompatible_releases() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("app");
    let index = dir.path().join("package-index");
    manifest(
        &root,
        &format!("{REQUEST}\ndemo-report = {{ version = '0.1.0', registry = 'alias' }}"),
    );
    fs::create_dir(&index).unwrap();
    let (_, release) = RELEASE.split_once("[[versions]]").unwrap();
    let both = format!(
        "{RELEASE}\n[[versions]]{}",
        release.replace("0.1.0", "1.0.0")
    );
    fs::write(index.join("demo-core.toml"), both).unwrap();
    fs::write(
        index.join("demo-report.toml"),
        format!(
            "{}\n[versions.dependencies]\ndemo-core = '1.0.0'\n",
            RELEASE.replace("demo-core", "demo-report")
        ),
    )
    .unwrap();
    fs::create_dir(root.join(".depbolt")).unwrap();
    let config = root.join(".depbolt/config.toml");
    fs::write(
        &config,
        format!("{CONFIG}[registries.alias]\npath = '../package-index/.'"),
    )
    .unwrap();
    let project = project::find_project(&root).unwrap();
    assert!(matches!(
        project.resolve_registry_versions(),
        Err(ResolutionError::Conflict(_))
    ));

    let other = dir.path().join("other");
    fs::create_dir(&other).unwrap();
    fs::copy(
        index.join("demo-report.toml"),
        other.join("demo-report.toml"),
    )
    .unwrap();
    fs::write(
        other.join("demo-core.toml"),
        RELEASE.replace("0.1.0", "1.0.0"),
    )
    .unwrap();
    fs::write(
        config,
        format!("{CONFIG}[registries.alias]\npath = '../other'"),
    )
    .unwrap();
    let selected = project.resolve_registry_versions().unwrap();
    assert_eq!(
        selected.keys().filter(|id| id.name == "demo-core").count(),
        2
    );
}

#[test]
fn rejects_missing_fields_mixed_sources_and_invalid_ranges() {
    let dir = tempfile::tempdir().unwrap();

    for fields in [
        "registry = 'local'",
        "version = '1.0.0'",
        "registry = 'Bad', version = '1.0.0'",
        "registry = 'local', version = '*'",
        "registry = 'local', version = '1.0.0', path = '.'",
        "registry = 'local', version = '1.0.0', git = 'repo', tag = 'v1'",
    ] {
        manifest(dir.path(), &format!("demo-core = {{ {fields} }}"));
        let error = project::find_project(dir.path()).unwrap_err();
        assert!(
            error.to_string().contains("dependencies.demo-core"),
            "{error}"
        );
    }
}

#[test]
fn requires_valid_config_only_for_registry_requests() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    manifest(root, "other = { path = '../other' }");
    assert!(
        project::find_project(root)
            .unwrap()
            .resolve_registry_versions()
            .unwrap()
            .is_empty()
    );
    manifest(root, REQUEST);
    let project = project::find_project(root).unwrap();
    assert!(
        project
            .resolve_registry_versions()
            .unwrap_err()
            .to_string()
            .contains("config.toml")
    );
    fs::create_dir(root.join(".depbolt")).unwrap();

    for (input, message) in [
        ("[registries.other]\npath = '.'", "unknown registry"),
        (
            "[registries.local]\nurl = 'https://example.org'",
            "registries.local.url",
        ),
        ("[registries.local]\npath = '/tmp'", "registries.local.path"),
        (
            "[registries.local]\npath = 'https://example.org'",
            "registries.local.path",
        ),
        ("[registries.Bad]\npath = '.'", "registries.Bad"),
    ] {
        fs::write(root.join(".depbolt/config.toml"), input).unwrap();
        let error = project.resolve_registry_versions().unwrap_err().to_string();
        assert!(
            error.contains("config.toml") && error.contains(message),
            "{error}"
        );
    }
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
            "commit.gpgSign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn publish(workspace: &Path, name: &str, child: bool) -> String {
    let repo = workspace.join(name);
    fs::create_dir_all(repo.join("include")).unwrap();
    let dependencies = if child {
        "demo-common = { version = '^0.1.0', registry = 'local' }"
    } else {
        ""
    };
    fs::write(
        repo.join("depbolt.toml"),
        format!(
            "schema-version = 1\n[package]\nname = '{name}'\nversion = '0.1.0'\n\
        [build]\nkind = 'header-only'\ninclude-dir = 'include'\ncpp-standard = 20\n\
        [dependencies]\n{dependencies}\n"
        ),
    )
    .unwrap();
    let header = if child {
        "#include <demo-common.hpp>\n"
    } else {
        "constexpr int answer = 42;\n"
    };
    fs::write(repo.join(format!("include/{name}.hpp")), header).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "publish"]);
    let commit = git(&repo, &["rev-parse", "HEAD"]);
    let requirements = if child {
        "[versions.dependencies]\ndemo-common = '^0.1.0'"
    } else {
        ""
    };
    fs::write(
        workspace.join(format!("package-index/{name}.toml")),
        format!(
            "schema-version = 1\nname = '{name}'\n[[versions]]\nversion = '0.1.0'\n\
         git = '../{name}'\ncommit = '{commit}'\n{requirements}\n"
        ),
    )
    .unwrap();
    commit
}

fn fixture(workspace: &Path) -> String {
    let root = workspace.join("app");
    manifest(&root, REQUEST);
    fs::create_dir(root.join(".depbolt")).unwrap();
    fs::write(root.join(".depbolt/config.toml"), CONFIG).unwrap();
    fs::create_dir(workspace.join("package-index")).unwrap();
    publish(workspace, "demo-common", false);
    publish(workspace, "demo-core", true)
}

fn depbolt(workspace: &Path, command: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_depbolt"))
        .current_dir(workspace.join("app"))
        .env("XDG_CACHE_HOME", workspace.join("cache"))
        .arg(command)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn locks_registry_graph_portably_and_reuses_cached_commits_offline() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("original");
    let commit = fixture(&workspace);
    depbolt(&workspace, "update");
    let root = workspace.join("app");
    let original = fs::read_to_string(root.join("depbolt.lock")).unwrap();
    assert!(!original.contains(dir.path().to_str().unwrap()));
    let locked = Lockfile::read(&root).unwrap().unwrap();
    assert_eq!(locked.schema_version(), 4);
    assert_eq!(locked.resolved_commit("demo-core"), Some(commit.as_str()));
    assert_eq!(locked.packages()["demo-core"].dependencies, ["demo-common"]);
    let pin = locked.packages()["demo-common"].registry.as_ref().unwrap();
    assert_eq!(pin.index, "../package-index");
    assert_eq!(pin.version, Version::new(0, 1, 0));

    let moved = dir.path().join("moved");
    fs::rename(&workspace, &moved).unwrap();
    let root = moved.join("app");
    depbolt(&moved, "update");
    assert_eq!(
        fs::read_to_string(root.join("depbolt.lock")).unwrap(),
        original
    );

    for name in ["package-index", "demo-common", "demo-core"] {
        fs::rename(moved.join(name), dir.path().join(name)).unwrap();
    }

    let offline = || {
        project::locked_sources(
            &root,
            &moved.join("cache/depbolt"),
            LockedSourceAccess::Offline,
        )
    };
    assert_eq!(offline().unwrap().len(), 2);
    fs::write(
        root.join(".depbolt/config.toml"),
        CONFIG.replace("package-index", "other"),
    )
    .unwrap();
    assert!(
        offline()
            .unwrap_err()
            .to_string()
            .contains("differs from depbolt.lock")
    );
}

#[test]
fn rejects_stale_metadata_and_invalid_pins_without_replacing_lockfile() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path();
    fixture(workspace);
    depbolt(workspace, "update");
    let root = workspace.join("app");
    let path = root.join("depbolt.lock");
    let original = fs::read_to_string(&path).unwrap();

    for invalid in [
        original.replacen("version = \"0.1.0\"", "version = \"1.0.0\"", 1),
        original.replacen("../package-index", "../other", 1),
        original.replacen("../package-index", "/absolute", 1),
        original.replace("^0.1.0", "^2.0.0"),
    ] {
        fs::write(&path, invalid).unwrap();
        assert!(Lockfile::read(&root).is_err(), "{original}");
    }

    fs::write(&path, &original).unwrap();
    let index = workspace.join("package-index/demo-core.toml");
    let metadata = fs::read_to_string(&index).unwrap();

    for (changed, message) in [
        (
            metadata.replace("version = '0.1.0'", "version = '0.1.1'"),
            "package.version",
        ),
        (metadata.replace("^0.1.0", "^2.0.0"), "version conflict"),
        (metadata.replace("^0.1.0", "0.1.0"), "dependencies differ"),
    ] {
        fs::write(&index, changed).unwrap();
        let error =
            project::update_local_lockfile(&root, &workspace.join("cache/depbolt")).unwrap_err();
        assert!(error.to_string().contains(message), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
    }
}

#[test]
#[ignore = "requires installed GCC, CMake, and Ninja"]
fn builds_transitive_registry_headers_from_cache_without_index() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path();
    fixture(workspace);
    let root = workspace.join("app");
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("src/main.cpp"),
        "#include <demo-core.hpp>\n\nint main() {\n    return answer == 42 ? 0 : 1;\n}\n",
    )
    .unwrap();
    depbolt(workspace, "update");

    for name in ["package-index", "demo-common", "demo-core"] {
        fs::rename(
            workspace.join(name),
            workspace.join(format!("{name}-hidden")),
        )
        .unwrap();
    }

    depbolt(workspace, "build");
    assert!(
        Command::new(root.join(".depbolt/build/debug/work/bin/app"))
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn explicit_update_advances_a_compatible_release_in_a_mixed_graph() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path();
    let first = fixture(workspace);
    let root = workspace.join("app");
    let cache = workspace.join("cache/depbolt");
    let local = workspace.join("extra");
    manifest(&local, "");
    let file = local.join("depbolt.toml");
    fs::write(
        &file,
        fs::read_to_string(&file)
            .unwrap()
            .replace("demo-cli", "extra"),
    )
    .unwrap();
    manifest(
        &root,
        &format!("{REQUEST}\nextra = {{ path = '../extra' }}"),
    );
    depbolt(workspace, "update");

    let second = publish_patch(workspace, "demo-core", &first, "^0.1.0");

    let sources = project::locked_sources(&root, &cache, LockedSourceAccess::Offline).unwrap();
    assert_eq!(sources["demo-core"].source.commit(), Some(first.as_str()));
    assert_eq!(sources.len(), 3);
    depbolt(workspace, "update");
    let locked = Lockfile::read(&root).unwrap().unwrap();
    assert_eq!(locked.resolved_commit("demo-core"), Some(second.as_str()));
    assert_eq!(
        locked.packages()["demo-core"]
            .registry
            .as_ref()
            .unwrap()
            .version,
        Version::new(0, 1, 1)
    );
}

#[test]
fn rejects_https_to_local_registry_edges_before_acquisition() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path();
    fixture(workspace);
    let file = workspace.join("package-index/demo-core.toml");
    let input = fs::read_to_string(&file).unwrap();
    fs::write(
        file,
        input.replace("../demo-core", "https://example.invalid/core.git"),
    )
    .unwrap();
    let cache = workspace.join("cache");
    let error = project::update_local_lockfile(&workspace.join("app"), &cache).unwrap_err();
    assert!(
        error.to_string().contains("may only require HTTPS"),
        "{error}"
    );
    assert!(!cache.exists());
}

fn publish_patch(workspace: &Path, name: &str, first: &str, requirement: &str) -> String {
    publish_version(workspace, name, first, "0.1.1", requirement)
}

fn publish_version(
    workspace: &Path,
    name: &str,
    first: &str,
    version: &str,
    requirement: &str,
) -> String {
    let repo = workspace.join(name);
    let file = repo.join("depbolt.toml");
    fs::write(
        &file,
        fs::read_to_string(&file)
            .unwrap()
            .replacen("0.1.0", version, 1)
            .replace("^0.1.0", requirement),
    )
    .unwrap();
    git(&repo, &["commit", "-qam", "patch release"]);
    let second = git(&repo, &["rev-parse", "HEAD"]);
    let index = workspace.join(format!("package-index/{name}.toml"));
    let metadata = fs::read_to_string(&index).unwrap();
    let (_, release) = metadata.split_once("[[versions]]").unwrap();
    let release = release
        .replace(first, &second)
        .replacen("0.1.0", version, 1)
        .replace("^0.1.0", requirement);
    fs::write(index, format!("{metadata}\n[[versions]]{release}")).unwrap();

    second
}

fn targeted(workspace: &Path, name: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_depbolt"))
        .current_dir(workspace.join("app"))
        .env("XDG_CACHE_HOME", workspace.join("cache"))
        .args(["update", name])
        .output()
        .unwrap()
}

#[test]
fn targeted_update_keeps_other_pins_and_accepts_transitive_targets() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path();
    let core = fixture(workspace);
    let common = git(&workspace.join("demo-common"), &["rev-parse", "HEAD"]);
    let extra = publish(workspace, "extra", false);
    let tools = publish(workspace, "tools", false);
    let repo = workspace.join("tools");
    git(&repo, &["tag", "stable"]);
    let root = workspace.join("app");
    manifest(
        &root,
        &format!(
            "{REQUEST}\nextra = {{ version = '^0.1.0', registry = 'local' }}\n\
                 tools = {{ git = '../tools', tag = 'stable' }}"
        ),
    );
    depbolt(workspace, "update");

    let new_core = publish_patch(workspace, "demo-core", &core, "^0.1.0");
    let new_common = publish_patch(workspace, "demo-common", &common, "");
    let new_extra = publish_patch(workspace, "extra", &extra, "");
    let new_tools = publish_patch(workspace, "tools", &tools, "");
    git(&repo, &["tag", "-f", "stable"]);

    for (name, expected_core, expected_common, expected_tools) in [
        ("demo-core", &new_core, &common, &tools),
        ("demo-common", &new_core, &new_common, &tools),
        ("tools", &new_core, &new_common, &new_tools),
    ] {
        let output = targeted(workspace, name);
        assert!(output.status.success(), "{output:?}");
        let lock = Lockfile::read(&root).unwrap().unwrap();

        for (package, expected) in [
            ("demo-core", expected_core),
            ("demo-common", expected_common),
            ("tools", expected_tools),
            ("extra", &extra),
        ] {
            assert_eq!(
                lock.packages()[package].source.commit(),
                Some(expected.as_str()),
                "{name} -> {package}"
            );
        }
    }

    depbolt(workspace, "update");
    let lock = Lockfile::read(&root).unwrap().unwrap();
    assert_eq!(lock.resolved_commit("extra"), Some(new_extra.as_str()));
}

#[test]
fn targeted_update_can_move_an_earlier_direct_dependency_when_required() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path();
    let core = fixture(workspace);
    let common = git(&workspace.join("demo-common"), &["rev-parse", "HEAD"]);
    let root = workspace.join("app");
    manifest(
        &root,
        &format!("{REQUEST}\ndemo-common = {{ version = '^0.1.0', registry = 'local' }}"),
    );
    depbolt(workspace, "update");
    let new_core = publish_patch(workspace, "demo-core", &core, "^0.1.1");
    let new_common = publish_patch(workspace, "demo-common", &common, "");

    let output = targeted(workspace, "demo-core");
    assert!(output.status.success(), "{output:?}");
    let lock = Lockfile::read(&root).unwrap().unwrap();
    assert_eq!(lock.resolved_commit("demo-core"), Some(new_core.as_str()));
    assert_eq!(
        lock.resolved_commit("demo-common"),
        Some(new_common.as_str())
    );
}

#[test]
fn targeted_update_preserves_lockfile_on_errors() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path();
    fixture(workspace);
    let root = workspace.join("app");
    let path = root.join("depbolt.lock");
    let missing = targeted(workspace, "demo-core");
    assert_eq!(missing.status.code(), Some(1));
    assert!(!path.exists());
    depbolt(workspace, "update");
    let original = fs::read(&path).unwrap();
    let index = workspace.join("package-index/demo-core.toml");
    let metadata = fs::read_to_string(&index).unwrap();
    let commit = git(&workspace.join("demo-core"), &["rev-parse", "HEAD"]);
    fs::write(&index, metadata.replace(&commit, &"1".repeat(commit.len()))).unwrap();
    let changed = targeted(workspace, "demo-common");
    assert_eq!(changed.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&changed.stderr).contains("changed since it was locked"));
    assert_eq!(fs::read(&path).unwrap(), original);

    fs::write(index, metadata.replace("^0.1.0", "^2.0.0")).unwrap();

    for (target, message) in [
        ("unknown", "not in depbolt.lock"),
        ("demo-core", "version conflict"),
    ] {
        let output = targeted(workspace, target);
        assert_eq!(output.status.code(), Some(1));
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(message),
            "{output:?}"
        );
        assert_eq!(fs::read(&path).unwrap(), original);
    }

    manifest(&root, &REQUEST.replace("^0.1.0", "0.1.0"));
    let stale = targeted(workspace, "demo-core");
    assert!(String::from_utf8_lossy(&stale.stderr).contains("does not match the manifest"));
    assert_eq!(fs::read(path).unwrap(), original);
}

#[test]
fn locked_update_checks_the_selected_graph_without_rewriting_it() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path();
    let core = fixture(workspace);
    let root = workspace.join("app");
    let path = root.join("depbolt.lock");
    let update = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_depbolt"))
            .current_dir(&root)
            .env("XDG_CACHE_HOME", workspace.join("cache"))
            .arg("update")
            .args(args)
            .output()
            .unwrap()
    };

    let missing = update(&["--locked"]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(!path.exists());
    assert!(!workspace.join("cache").exists());

    let initial = update(&["--offline"]);
    assert!(initial.status.success(), "{initial:?}");
    let original = format!(
        "# keep this comment\n{}",
        fs::read_to_string(&path).unwrap()
    );
    fs::write(&path, &original).unwrap();
    let verified = update(&["--locked", "--offline"]);
    assert!(verified.status.success(), "{verified:?}");
    assert!(verified.stdout.starts_with(b"Verified lockfile "));
    assert_eq!(fs::read_to_string(&path).unwrap(), original);

    let new_core = publish_patch(workspace, "demo-core", &core, "^0.1.0");

    for args in [&["--locked"][..], &["--offline", "demo-core", "--locked"]] {
        let changed = update(args);
        assert_eq!(changed.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&changed.stderr).contains("would change"));
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
    }

    let unchanged = update(&["demo-common", "--locked", "--offline"]);
    assert!(unchanged.status.success(), "{unchanged:?}");
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    let applied = update(&["demo-core", "--offline"]);
    assert!(applied.status.success(), "{applied:?}");
    let lock = Lockfile::read(&root).unwrap().unwrap();
    assert_eq!(lock.resolved_commit("demo-core"), Some(new_core.as_str()));
}

#[test]
fn prerelease_pin_round_trips_only_with_explicit_consent() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path();
    let first = fixture(workspace);
    let root = workspace.join("app");
    let rc = publish_version(workspace, "demo-core", &first, "0.1.1-rc.1", "^0.1.0");
    depbolt(workspace, "update");
    let locked = Lockfile::read(&root).unwrap().unwrap();
    assert_eq!(locked.resolved_commit("demo-core"), Some(first.as_str()));

    manifest(&root, &REQUEST.replace("^0.1.0", "^0.1.1-rc.1"));
    depbolt(workspace, "update");
    let locked = Lockfile::read(&root).unwrap().unwrap();
    assert_eq!(locked.resolved_commit("demo-core"), Some(rc.as_str()));
    let pin = locked.packages()["demo-core"].registry.as_ref().unwrap();
    assert_eq!(pin.version, Version::parse("0.1.1-rc.1").unwrap());

    let file = root.join("depbolt.lock");
    let tampered = fs::read_to_string(&file)
        .unwrap()
        .replace("^0.1.1-rc.1", "^0.1.0");
    fs::write(file, tampered).unwrap();
    assert!(Lockfile::read(&root).is_err());
}

#[test]
fn workspace_members_lock_incompatible_major_versions_independently() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let first = fixture(root);
    let second = publish_version(root, "demo-core", &first, "2.0.0", "^0.1.0");
    let other = root.join("other");
    manifest(&other, &REQUEST.replace("^0.1.0", "^2.0.0"));
    fs::create_dir(other.join(".depbolt")).unwrap();
    fs::write(other.join(".depbolt/config.toml"), CONFIG).unwrap();
    fs::write(
        root.join("depbolt-workspace.toml"),
        "members = ['app', 'other']",
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_depbolt"))
        .current_dir(root)
        .env("XDG_CACHE_HOME", root.join("cache"))
        .args(["update", "--offline"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");

    for (member, commit) in [("app", first), ("other", second)] {
        let lock = Lockfile::read(&root.join(member)).unwrap().unwrap();
        assert_eq!(lock.resolved_commit("demo-core"), Some(commit.as_str()));
    }

    assert!(!root.join("depbolt.lock").exists());
}

#[test]
fn pinned_git_features_use_the_commit_manifest_and_reject_unknown_names() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let app = root.join("app");
    let repo = root.join("report");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    fs::write(
        repo.join("depbolt.toml"),
        r#"schema-version=1
[package]
name="report"
version="1.0.0"
[build]
kind="cmake-library"
cpp-standard=20
cmake-package="Report"
target="Report::report"
linkage=["static","shared"]
[features.markdown]
cmake-options={MARKDOWN=true}
"#,
    )
    .unwrap();
    git(&repo, &["add", "depbolt.toml"]);
    git(&repo, &["commit", "-qm", "report"]);
    let commit = git(&repo, &["rev-parse", "HEAD"]);
    let request = |name: &str| {
        manifest(
            &app,
            &format!(
                "report={{git='../report',commit='{commit}',linkage='shared',features=['{name}']}}"
            ),
        )
    };
    request("markdown");
    let cache = root.join("cache");
    let lock = project::update_local_lockfile(&app, &cache).unwrap();
    let original = fs::read_to_string(&lock).unwrap();
    assert!(original.contains("MARKDOWN = true"));
    fs::write(repo.join("depbolt.toml"), "invalid").unwrap();
    project::locked_sources(&app, &cache, LockedSourceAccess::Offline).unwrap();
    request("unknown");
    let error = project::update_local_lockfile(&app, &cache).unwrap_err();
    assert!(error.to_string().contains("unknown feature"), "{error}");
    assert_eq!(fs::read_to_string(lock).unwrap(), original);

    let index = root.join("package-index");
    fs::create_dir(&index).unwrap();
    fs::create_dir_all(app.join(".depbolt")).unwrap();
    fs::write(app.join(".depbolt/config.toml"), CONFIG).unwrap();
    manifest(
        &app,
        "report={version='1.0.0',registry='local',linkage='shared'}",
    );
    fs::write(index.join("report.toml"), format!(
        "schema-version=1\nname='report'\n[[versions]]\nversion='1.0.0'\n\
        git='../report'\ncommit='{commit}'\n[versions.features.markdown]\ncmake-options={{MARKDOWN=true}}"
    )).unwrap();
    let lock = project::update_local_lockfile(&app, &cache).unwrap();
    assert!(
        fs::read_to_string(lock)
            .unwrap()
            .contains("linkage = \"shared\"")
    );
    fs::rename(index, root.join("offline")).unwrap();
    project::locked_sources(&app, &cache, LockedSourceAccess::Offline).unwrap();
}

#[test]
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn registry_solver_uses_target_edges_in_root_and_index() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("app");
    let index = dir.path().join("package-index");
    manifest(&root, &format!("[target.linux.dependencies]\n{REQUEST}"));
    fs::create_dir(&index).unwrap();
    fs::create_dir(root.join(".depbolt")).unwrap();
    fs::write(root.join(".depbolt/config.toml"), CONFIG).unwrap();
    fs::write(index.join("demo-core.toml"),format!("{RELEASE}\n[versions.target.linux-x86_64.dependencies]\nleaf='^0.1.0'\n[versions.target.linux-aarch64.dependencies]\nabsent='1.0.0'\n")).unwrap();
    fs::write(
        index.join("leaf.toml"),
        RELEASE.replace("demo-core", "leaf"),
    )
    .unwrap();
    let project = project::find_project(&root).unwrap();
    let selected = project.resolve_registry_versions().unwrap();
    assert_eq!(selected.len(), 2);
    assert!(selected.keys().any(|id| id.name == "leaf"));
}

const OVERRIDE: &str = "[[overrides]]\nname = 'demo-common'\nfrom = 'local'\nregistry = 'team'";
const TEAM: &str = "[registries.team]\npath = '../fork/package-index'\n";

fn fork_fixture(workspace: &Path) -> String {
    fixture(workspace);
    let root = workspace.join("app");
    let fork = workspace.join("fork");
    fs::create_dir_all(fork.join("package-index")).unwrap();
    let first = publish(&fork, "demo-common", false);
    let repo = fork.join("demo-common");
    fs::write(
        repo.join("include/demo-common.hpp"),
        "constexpr int answer = 43;\n",
    )
    .unwrap();
    git(&repo, &["commit", "-qam", "hotfix"]);
    let commit = git(&repo, &["rev-parse", "HEAD"]);
    let entry = fork.join("package-index/demo-common.toml");
    let metadata = fs::read_to_string(&entry).unwrap();
    fs::write(entry, metadata.replace(&first, &commit)).unwrap();
    fs::write(root.join(".depbolt/config.toml"), format!("{CONFIG}{TEAM}")).unwrap();
    manifest(&root, &format!("{REQUEST}\n{OVERRIDE}"));
    commit
}

#[test]
fn override_unifies_direct_and_transitive_requests_and_requires_explicit_update_to_revert() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path();
    let commit = fork_fixture(workspace);
    let root = workspace.join("app");
    let requests = format!("{REQUEST}\ndemo-common = {{ version = '^0.1.0', registry = 'local' }}");
    manifest(&root, &format!("{requests}\n{OVERRIDE}"));
    depbolt(workspace, "update");
    let lock = Lockfile::read(&root).unwrap().unwrap();
    assert_eq!(lock.schema_version(), 6);
    assert_eq!(lock.packages().len(), 2);
    assert_eq!(lock.resolved_commit("demo-common"), Some(commit.as_str()));
    let pin = lock.packages()["demo-common"].registry.as_ref().unwrap();
    assert_eq!(pin.index, "../fork/package-index");
    assert_eq!(pin.version, Version::new(0, 1, 0));
    depbolt(workspace, "tree");

    let offline = || {
        project::locked_sources(
            &root,
            &workspace.join("cache/depbolt"),
            LockedSourceAccess::Offline,
        )
    };
    let config = root.join(".depbolt/config.toml");
    fs::write(
        &config,
        format!("{CONFIG}{}", TEAM.replace("fork", "other")),
    )
    .unwrap();
    assert!(
        offline()
            .unwrap_err()
            .to_string()
            .contains("override paths")
    );
    fs::write(config, format!("{CONFIG}{TEAM}")).unwrap();
    manifest(&root, &requests);
    assert!(offline().unwrap_err().to_string().contains("overrides"));
    depbolt(workspace, "update");
    let restored = Lockfile::read(&root).unwrap().unwrap();
    assert_eq!(restored.schema_version(), 4);
    assert_ne!(
        restored.resolved_commit("demo-common"),
        Some(commit.as_str())
    );
}

#[test]
fn override_has_no_fallback_and_rejects_malformed_or_ambiguous_rules() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path();
    fork_fixture(workspace);
    let root = workspace.join("app");
    depbolt(workspace, "update");
    let lock = root.join("depbolt.lock");
    let old = fs::read(&lock).unwrap();
    let entry = workspace.join("fork/package-index/demo-common.toml");
    let original = fs::read_to_string(&entry).unwrap();
    fs::write(&entry, original.replace("0.1.0", "1.0.0")).unwrap();
    let update = || project::update_local_lockfile(&root, &workspace.join("cache/depbolt"));
    assert!(
        update()
            .unwrap_err()
            .to_string()
            .contains("version conflict")
    );
    fs::rename(&entry, workspace.join("hidden.toml")).unwrap();
    assert!(
        update()
            .unwrap_err()
            .to_string()
            .contains("demo-common.toml")
    );

    for rule in [
        format!("{OVERRIDE}\n{OVERRIDE}"),
        format!(
            "{OVERRIDE}\n{}",
            OVERRIDE
                .replace("'local'", "'team'")
                .replace("registry = 'team'", "registry = 'third'")
        ),
        OVERRIDE.replace("team", "unknown"),
        OVERRIDE.replace("team", "local"),
        OVERRIDE.replace("from", "path"),
    ] {
        manifest(&root, &format!("{REQUEST}\n{rule}"));
        assert!(update().is_err(), "{rule}");
    }

    manifest(&root, &format!("{REQUEST}\n{OVERRIDE}"));
    fs::write(
        root.join(".depbolt/config.toml"),
        format!("{CONFIG}{}", TEAM.replace("fork/", "")),
    )
    .unwrap();
    assert!(update().unwrap_err().to_string().contains("self-reference"));
    assert_eq!(fs::read(lock).unwrap(), old);
}

#[test]
#[ignore = "requires installed GCC, CMake, and Ninja"]
fn builds_transitive_override_from_cache_without_either_index() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path();
    fork_fixture(workspace);
    let root = workspace.join("app");
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("src/main.cpp"),
        "#include <demo-core.hpp>\n\nint main() {\n    return answer == 43 ? 0 : 1;\n}\n",
    )
    .unwrap();
    depbolt(workspace, "update");

    for name in ["package-index", "fork", "demo-common", "demo-core"] {
        fs::rename(
            workspace.join(name),
            workspace.join(format!("{name}-hidden")),
        )
        .unwrap();
    }

    depbolt(workspace, "build");
    assert!(
        Command::new(root.join(".depbolt/build/debug/work/bin/app"))
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn override_follows_canonical_origin_and_resolves_children_from_fork_index() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path();
    fork_fixture(workspace);
    let root = workspace.join("app");
    let fork = workspace.join("fork");
    let commit = publish(&fork, "demo-core", true);
    let rule = OVERRIDE
        .replace("demo-common", "demo-core")
        .replace("local", "alias");
    fs::write(
        root.join(".depbolt/config.toml"),
        format!("{CONFIG}{TEAM}[registries.alias]\npath = '../package-index/.'\n"),
    )
    .unwrap();
    manifest(&root, &format!("{REQUEST}\n{rule}"));
    depbolt(workspace, "update");
    let lock = Lockfile::read(&root).unwrap().unwrap();
    assert_eq!(lock.resolved_commit("demo-core"), Some(commit.as_str()));

    for name in ["demo-core", "demo-common"] {
        let pin = lock.packages()[name].registry.as_ref().unwrap();
        assert_eq!(pin.index, "../fork/package-index");
    }

    let path = root.join("depbolt.lock");
    let original = fs::read_to_string(&path).unwrap();
    let tampered = original.replacen(
        "target-index = \"../fork/package-index\"",
        "target-index = \"../other\"",
        1,
    );
    assert_ne!(original, tampered);
    fs::write(path, tampered).unwrap();
    assert!(
        !Command::new(env!("CARGO_BIN_EXE_depbolt"))
            .current_dir(root)
            .arg("tree")
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn override_preserves_constraints_when_a_direct_request_already_uses_the_fork() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path();
    fork_fixture(workspace);
    let root = workspace.join("app");
    let index = workspace.join("fork/package-index/demo-common.toml");
    let first = fs::read_to_string(&index).unwrap();
    let (_, release) = first.split_once("[[versions]]").unwrap();
    fs::write(
        &index,
        format!("{first}\n[[versions]]{}", release.replace("0.1.0", "1.0.0")),
    )
    .unwrap();
    manifest(
        &root,
        &format!(
            "{REQUEST}\ndemo-common = {{ version = '^1.0.0', registry = 'team' }}\n{OVERRIDE}"
        ),
    );
    let project = project::find_project(&root).unwrap();
    assert!(matches!(
        project.resolve_registry_versions(),
        Err(ResolutionError::Conflict(_))
    ));
}

#[test]
fn local_only_refuses_remote_update_before_acquiring_sources_or_replacing_lockfile() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    manifest(root, "'vendor/lib' = '^1.0.0'");
    let lock = root.join("depbolt.lock");
    let original = "schema-version = 1\n[dependencies]\n";
    fs::write(&lock, original).unwrap();
    let cache = root.join("cache");
    let error = project::update_local_lockfile(root, &cache).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("remote registry resolution requires network access"),
        "{error}"
    );
    assert!(!cache.exists());
    assert_eq!(fs::read_to_string(lock).unwrap(), original);
}

#[test]
fn rejects_malformed_qualified_names_and_non_registry_sources() {
    let dir = tempfile::tempdir().unwrap();

    for dependency in [
        "'Bad/lib' = '1.0.0'",
        "'vendor/lib/extra' = '1.0.0'",
        "'vendor/lib' = { path = '../lib' }",
        "'vendor/lib' = { git = '../lib', tag = 'v1' }",
        "'vendor/lib' = { version = '1.0.0', path = '.' }",
        "'vendor/lib' = { version = '1.0.0', registry = 'https://example.org/team' }",
        "'vendor/lib' = '^2.0'",
        "lib = '1.0.0'",
    ] {
        manifest(dir.path(), dependency);
        assert!(project::find_project(dir.path()).is_err(), "{dependency}");
    }
}

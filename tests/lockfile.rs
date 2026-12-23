use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::Path;

use depbolt::lockfile::{LOCKFILE_FILE_NAME, Lockfile};
use depbolt::manifest::{MANIFEST_FILE_NAME, Manifest};

const FIRST: &str = "0123456789abcdef0123456789abcdef01234567";
const SECOND: &str = "1123456789abcdef0123456789abcdef01234567";
const SOURCE: &str = "./nonexistent-source";

#[test]
fn returns_the_locked_commit_without_contacting_the_source() {
    let project = tempfile::tempdir().unwrap();
    let lockfile = read_example(project.path());
    let manifest = read_manifest(
        project.path(),
        &format!("# changed comment\ndemo-core = {{ tag = 'v1', git = '{SOURCE}' }}"),
    );
    assert!(!project.path().join(SOURCE).exists());
    lockfile
        .check_manifest(&manifest)
        .expect("only the parsed requirements should matter");
    assert_eq!(lockfile.resolved_commit("demo-core"), Some(FIRST));
    assert_eq!(lockfile.resolved_commit("other"), None);
}

#[test]
fn compares_full_commit_ids_without_regard_to_hex_case() {
    let project = tempfile::tempdir().unwrap();
    let commit = "Ab".repeat(32);
    let lower = commit.to_ascii_lowercase();
    write_lock(
        project.path(),
        &format!(
            "schema-version = 1\n[dependencies.demo-core]\n\
             git = '{SOURCE}'\ncommit = '{lower}'\nresolved-commit = '{commit}'\n"
        ),
    );
    let manifest = read_manifest(
        project.path(),
        &format!("demo-core = {{ git = '{SOURCE}', commit = '{commit}' }}"),
    );
    let lockfile = Lockfile::read(project.path()).unwrap().unwrap();
    lockfile.check_manifest(&manifest).unwrap();
    assert_eq!(lockfile.resolved_commit("demo-core"), Some(lower.as_str()));
}

#[test]
fn dependency_order_does_not_affect_matching() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    write_lock(
        root,
        &format!(
            "schema-version = 1\n\
             [dependencies.tool]\ngit = 'https://example.org/tool.git'\nbranch = 'main'\n\
             resolved-commit = '{SECOND}'\n\
             [dependencies.demo-core]\ngit = '{SOURCE}'\ntag = 'v1'\nresolved-commit = '{FIRST}'\n"
        ),
    );
    let manifest = read_manifest(
        root,
        &format!(
            "demo-core = {{ git = '{SOURCE}', tag = 'v1' }}\n\
             tool = {{ git = 'https://example.org/tool.git', branch = 'main' }}"
        ),
    );
    let lockfile = Lockfile::read(root).unwrap().unwrap();
    lockfile.check_manifest(&manifest).unwrap();
    assert_eq!(lockfile.resolved_commit("tool"), Some(SECOND));
}

#[test]
fn reports_missing_extra_and_changed_requirements_separately() {
    let project = tempfile::tempdir().unwrap();
    let lockfile = read_example(project.path());
    for (entry, name, reason) in [
        (
            format!("other = {{ git = '{SOURCE}', tag = 'v1' }}"),
            "other",
            "missing from lockfile",
        ),
        (
            String::new(),
            "demo-core",
            "in lockfile but not in manifest",
        ),
        (
            "demo-core = { git = '../different-source', tag = 'v1' }".into(),
            "demo-core",
            "Git location differs",
        ),
        (
            format!("demo-core = {{ git = '{SOURCE}', tag = 'v2' }}"),
            "demo-core",
            "Git reference differs",
        ),
        (
            format!("demo-core = {{ git = '{SOURCE}', branch = 'v1' }}"),
            "demo-core",
            "Git reference differs",
        ),
    ] {
        let manifest = read_manifest(project.path(), &entry);
        let error = lockfile.check_manifest(&manifest).unwrap_err().to_string();
        assert!(error.contains(name) && error.contains(reason), "{error}");
    }
}

#[test]
fn distinguishes_an_absent_lockfile_from_an_empty_one_and_a_path_conflict() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    assert!(Lockfile::read(root).unwrap().is_none());
    fs::create_dir(root.join(LOCKFILE_FILE_NAME)).unwrap();
    assert_read_error(root, "expected a regular lockfile");
    fs::remove_dir(root.join(LOCKFILE_FILE_NAME)).unwrap();

    write_lock(root, "schema-version = 1\n[dependencies]\n");
    let lockfile = Lockfile::read(root).unwrap().unwrap();
    lockfile.check_manifest(&read_manifest(root, "")).unwrap();
}

#[cfg(unix)]
#[test]
fn rejects_a_dangling_symlink_instead_of_treating_it_as_absent() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    std::os::unix::fs::symlink(root.join("missing"), root.join(LOCKFILE_FILE_NAME)).unwrap();
    assert_read_error(root, "expected a regular lockfile");
}

#[test]
fn reports_invalid_toml_and_schema_with_the_file_path() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    for (input, message) in [
        ("schema-version = [", "line 1"),
        ("schema-version = 1\nschema-version = 1", "duplicate key"),
        ("schema-version = 9", "unsupported lockfile version 9"),
        (
            "schema-version = 2\n[dependencies]",
            "packages: missing required field",
        ),
        (
            "schema-version = '1'",
            "schema-version: expected an integer",
        ),
        ("schema-version = 1", "dependencies: missing required field"),
        (
            "schema-version = 1\ndependencies = 42",
            "dependencies: expected a table",
        ),
        ("schema-version = 1\nextra = true", "extra: unknown field"),
    ] {
        write_lock(root, input);
        assert_read_error(root, message);
    }
}

#[test]
fn rejects_invalid_locked_dependency_fields_and_nonportable_local_sources() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    for (name, entry, field) in [
        ("Bad", "", "Bad: expected a valid package name"),
        (
            "demo",
            "git = '../repo'\ntag = 'v1'",
            "resolved-commit: missing",
        ),
        (
            "demo",
            "git = '../repo'\ntag = 'v1'\nresolved-commit = 'abcd'",
            "resolved-commit: expected a full Git commit hash",
        ),
        (
            "demo",
            "git = '../repo'\ntag = 'v1'\nbranch = 'v1'",
            "expected exactly one of tag, branch, or commit",
        ),
        ("demo", "path = '../repo'", "path: unknown field"),
        (
            "demo",
            "git = '/home/me/repo'\ntag = 'v1'",
            "git: local Git sources",
        ),
        (
            "demo",
            "git = 'file:///home/me/repo'\ntag = 'v1'",
            "git: local Git sources",
        ),
    ] {
        write_lock(
            root,
            &format!("schema-version = 1\n[dependencies.{name}]\n{entry}"),
        );
        assert_read_error(root, field);
    }
    write_lock(
        root,
        &format!(
            "schema-version = 1\n[dependencies.demo]\n\
             git = 'https://example.org/repo.git'\ncommit = '{FIRST}'\nresolved-commit = '{SECOND}'"
        ),
    );
    assert_read_error(root, "dependencies.demo.resolved-commit: does not match");
}

#[test]
fn writes_a_canonical_lockfile_and_round_trips_the_same_resolution() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let manifest = read_manifest(
        root,
        &format!(
            "z-tool = {{ git = 'ssh://example.org/tool.git', commit = '{}' }}\n\
             a-core = {{ git = '{SOURCE}', tag = 'v1' }}",
            SECOND.to_ascii_uppercase()
        ),
    );
    let commits = BTreeMap::from([
        ("z-tool".into(), SECOND.to_ascii_uppercase()),
        ("a-core".into(), FIRST.to_ascii_uppercase()),
    ]);
    Lockfile::write_resolved(root, &manifest, &commits)
        .expect("first write must create depbolt.lock");
    let path = root.join(LOCKFILE_FILE_NAME);
    let first = fs::read_to_string(&path).unwrap();
    assert_eq!(
        first,
        format!(
            "schema-version = 1\n\n\
             [dependencies.a-core]\ngit = \"{SOURCE}\"\ntag = \"v1\"\nresolved-commit = \"{FIRST}\"\n\n\
             [dependencies.z-tool]\ngit = \"ssh://example.org/tool.git\"\ncommit = \"{SECOND}\"\n\
             resolved-commit = \"{SECOND}\"\n"
        )
    );
    Lockfile::write_resolved(root, &manifest, &commits).unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), first);
    let read = Lockfile::read(root).unwrap().unwrap();
    read.check_manifest(&manifest).unwrap();
    assert_eq!(read.resolved_commit("a-core"), Some(FIRST));
    assert_eq!(read.resolved_commit("z-tool"), Some(SECOND));
}

#[test]
fn escapes_git_strings_losslessly() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let manifest = read_manifest(
        root,
        r#"demo = { git = '../name with "quotes"\and-slash', branch = 'v1\path' }"#,
    );
    let commits = BTreeMap::from([("demo".into(), FIRST.into())]);
    Lockfile::write_resolved(root, &manifest, &commits).unwrap();
    Lockfile::read(root)
        .unwrap()
        .unwrap()
        .check_manifest(&manifest)
        .expect("a round trip must preserve the exact strings");
}

#[test]
fn atomically_replaces_an_outdated_lockfile_with_an_empty_resolution() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    read_example(root);
    let path = root.join(LOCKFILE_FILE_NAME);
    let original = fs::read_to_string(&path).unwrap();
    let mut previous_reader = fs::File::open(&path).unwrap();
    let manifest = read_manifest(root, "");
    Lockfile::write_resolved(root, &manifest, &BTreeMap::new()).unwrap();
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "schema-version = 1\n\n[dependencies]\n"
    );
    let mut previous_contents = String::new();
    previous_reader
        .read_to_string(&mut previous_contents)
        .unwrap();
    assert_eq!(
        previous_contents, original,
        "open readers retain the previous file"
    );
    Lockfile::read(root)
        .unwrap()
        .unwrap()
        .check_manifest(&manifest)
        .unwrap();
}

#[test]
fn rejects_incomplete_excess_or_invalid_commit_ids_without_replacing_the_lockfile() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    read_example(root);
    let path = root.join(LOCKFILE_FILE_NAME);
    let original = fs::read(&path).unwrap();
    let manifest = read_manifest(
        root,
        &format!("demo-core = {{ git = '{SOURCE}', commit = '{FIRST}' }}"),
    );
    for (commits, expected) in [
        (BTreeMap::new(), "demo-core: missing resolved commit"),
        (
            BTreeMap::from([
                ("demo-core".into(), FIRST.into()),
                ("extra".into(), FIRST.into()),
            ]),
            "extra: resolved commit has no manifest dependency",
        ),
        (
            BTreeMap::from([("demo-core".into(), "abc123".into())]),
            "resolved-commit: expected a full Git commit hash",
        ),
        (
            BTreeMap::from([("demo-core".into(), SECOND.into())]),
            "resolved-commit: does not match the requested commit",
        ),
    ] {
        let error = Lockfile::write_resolved(root, &manifest, &commits)
            .unwrap_err()
            .to_string();
        assert!(error.contains(expected), "{error}");
        assert_eq!(fs::read(&path).unwrap(), original);
    }
}

#[test]
fn refuses_to_overwrite_an_invalid_or_unsupported_existing_file() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let manifest = read_manifest(root, "");
    let path = root.join(LOCKFILE_FILE_NAME);
    for content in ["schema-version = [", "schema-version = 2\n[dependencies]\n"] {
        write_lock(root, content);
        Lockfile::write_resolved(root, &manifest, &BTreeMap::new()).unwrap_err();
        assert_eq!(fs::read_to_string(&path).unwrap(), content);
    }
}

#[test]
fn rejects_a_resolution_if_manifest_requirements_changed_since_the_snapshot() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    read_example(root);
    let path = root.join(LOCKFILE_FILE_NAME);
    let original = fs::read(&path).unwrap();
    let snapshot = read_manifest(
        root,
        &format!("demo-core = {{ git = '{SOURCE}', tag = 'v1' }}"),
    );
    read_manifest(
        root,
        &format!("demo-core = {{ git = '{SOURCE}', tag = 'v2' }}"),
    );
    let commits = BTreeMap::from([("demo-core".into(), FIRST.into())]);
    let error = Lockfile::write_resolved(root, &snapshot, &commits)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("resolution does not match the current manifest"),
        "{error}"
    );
    assert!(error.contains("demo-core"), "{error}");
    assert_eq!(fs::read(path).unwrap(), original);
}

#[test]
fn refuses_to_write_a_nonportable_source_from_an_otherwise_valid_manifest() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let manifest = read_manifest(root, "demo = { git = '/home/me/demo', tag = 'v1' }");
    let commits = BTreeMap::from([("demo".into(), FIRST.into())]);
    let error = Lockfile::write_resolved(root, &manifest, &commits)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("dependencies.demo.git: local Git sources"),
        "{error}"
    );
    assert!(!root.join(LOCKFILE_FILE_NAME).exists());
}

#[test]
fn schema_two_accepts_a_shared_node_and_preserves_direct_requirements() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    write_lock(root, &graph_example());
    let lock = Lockfile::read(root).unwrap().unwrap();
    let manifest = read_manifest(
        root,
        &format!(
            "a = {{ git = './libs/../a', tag = 'v1' }}\nb = {{ git = 'b', commit = '{SECOND}' }}"
        ),
    );
    lock.check_manifest(&manifest).unwrap();
    assert_eq!(lock.schema_version(), 2);
    assert_eq!(lock.packages().len(), 3);
    assert_eq!(lock.packages()["a"].source.location(), "a");
    assert_eq!(lock.packages()["a"].dependencies, ["core"]);
    assert_eq!(lock.packages()["b"].dependencies, ["core"]);
    assert!(lock.packages()["core"].dependencies.is_empty());
    assert_eq!(lock.packages()["core"].source.commit().unwrap(), FIRST);
    assert_eq!(lock.resolved_commit("a"), Some(FIRST));
    assert!(!root.join("a").exists());
}

#[test]
fn schema_two_rejects_invalid_graphs_before_git_access() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let original = graph_example();
    for (input, message) in [
        (
            original.replace("dependencies = ['core']", "dependencies = ['missing']"),
            "missing package",
        ),
        (
            original.replace("dependencies = ['core']", "dependencies = ['core', 'core']"),
            "unique and sorted",
        ),
        (
            original.replace("dependencies = ['core']", "dependencies = ['core', 'a']"),
            "unique and sorted",
        ),
        (
            original.replace("dependencies = ['core']", "dependencies = [42]"),
            "valid package names",
        ),
        (
            original.replace("dependencies = []", "dependencies = ['a']"),
            "dependency cycle: a -> core -> a",
        ),
        (
            original.replace("dependencies = ['core']", "dependencies = []"),
            "unreachable",
        ),
        (
            original.replace("[packages.core]", "[packages.other]"),
            "missing package",
        ),
        (
            original.replace("git = 'core'", "git = 'a'"),
            "alias conflict",
        ),
        (
            original.replace("[packages.a]\ngit = 'a'", "[packages.a]\ngit = 'different'"),
            "does not match the direct source",
        ),
        (
            original.replace(
                &format!("[packages.a]\ngit = 'a'\nresolved-commit = '{FIRST}'"),
                &format!("[packages.a]\ngit = 'a'\nresolved-commit = '{SECOND}'"),
            ),
            "does not match the direct commit",
        ),
        (
            original.replace("git = 'core'", "git = './core'"),
            "normalized project-relative source",
        ),
        (
            original.replace("git = 'core'", "git = '/tmp/core'"),
            "expected a relative repository path",
        ),
        (
            original.replace(
                "git = 'core'",
                "git = 'https://user:placeholder@example.org/core'",
            ),
            "must omit credentials",
        ),
        (
            original.replace("dependencies = []", "dependencies = []\nextra = true"),
            "unknown field",
        ),
        (
            original.replace("dependencies = []", ""),
            "dependencies: missing required field",
        ),
        (
            original.replace(
                &format!(
                    "[packages.core]\ngit = 'core'\nresolved-commit = '{}'",
                    FIRST.to_ascii_uppercase()
                ),
                "[packages.core]\ngit = 'core'\nresolved-commit = 'abcd'",
            ),
            "expected a full Git commit hash",
        ),
        (
            original
                .replace("git = './libs/../a'", "git = 'https://example.org/a.git'")
                .replace(
                    "[packages.a]\ngit = 'a'",
                    "[packages.a]\ngit = 'https://example.org/a.git'",
                ),
            "only require HTTPS",
        ),
    ] {
        assert_ne!(
            input, original,
            "fixture mutation must change the graph: {message}"
        );
        write_lock(root, &input);
        assert_read_error(root, message);
    }
}

#[test]
fn schema_two_rejects_a_package_using_the_root_name() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    write_lock(root, &graph_example().replace("core", "demo"));
    let lock = Lockfile::read(root).unwrap().unwrap();
    let manifest = read_manifest(
        root,
        &format!(
            "a = {{ git = './libs/../a', tag = 'v1' }}\nb = {{ git = 'b', commit = '{SECOND}' }}"
        ),
    );
    let error = lock.check_manifest(&manifest).unwrap_err().to_string();
    assert!(error.contains("reserved root package name"), "{error}");
}

#[test]
fn schema_one_packages_are_available_as_leaves_and_upgrade_to_empty_schema_two() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let legacy = read_example(root);
    assert_eq!(legacy.schema_version(), 1);
    assert_eq!(legacy.packages()["demo-core"].source.location(), SOURCE);
    assert!(legacy.packages()["demo-core"].dependencies.is_empty());
    let manifest = read_manifest(root, "");
    Lockfile::write_graph(root, &manifest, &BTreeMap::new()).unwrap();
    let content = fs::read_to_string(root.join(LOCKFILE_FILE_NAME)).unwrap();
    assert_eq!(
        content,
        "schema-version = 2\n\n[dependencies]\n\n[packages]\n"
    );
    let upgraded = Lockfile::read(root).unwrap().unwrap();
    upgraded.check_manifest(&manifest).unwrap();
    assert_eq!(upgraded.schema_version(), 2);
    assert!(upgraded.packages().is_empty());
    Lockfile::write_resolved(root, &manifest, &BTreeMap::new()).unwrap_err();
    assert_eq!(
        fs::read_to_string(root.join(LOCKFILE_FILE_NAME)).unwrap(),
        content
    );
}

fn graph_example() -> String {
    format!(
        "schema-version = 2\n[dependencies.a]\ngit = './libs/../a'\ntag = 'v1'\nresolved-commit = '{FIRST}'\n[dependencies.b]\ngit = 'b'\ncommit = '{SECOND}'\nresolved-commit = '{SECOND}'\n[packages.a]\ngit = 'a'\nresolved-commit = '{FIRST}'\ndependencies = ['core']\n[packages.b]\ngit = 'b'\nresolved-commit = '{SECOND}'\ndependencies = ['core']\n[packages.core]\ngit = 'core'\nresolved-commit = '{}'\ndependencies = []\n",
        FIRST.to_ascii_uppercase()
    )
}

fn assert_read_error(root: &Path, expected: &str) {
    let error = Lockfile::read(root)
        .expect_err("invalid lockfile")
        .to_string();
    let path = root.join(LOCKFILE_FILE_NAME);
    assert!(error.starts_with(&path.display().to_string()), "{error}");
    assert!(
        error.contains(expected),
        "expected {expected:?}; got {error}"
    );
}

fn read_example(root: &Path) -> Lockfile {
    write_lock(
        root,
        &format!(
            "schema-version = 1\n[dependencies.demo-core]\n\
             git = '{SOURCE}'\ntag = 'v1'\nresolved-commit = '{FIRST}'\n"
        ),
    );
    Lockfile::read(root).unwrap().expect("lockfile is present")
}

fn write_lock(root: &Path, content: &str) {
    fs::write(root.join(LOCKFILE_FILE_NAME), content).unwrap();
}

fn read_manifest(root: &Path, dependencies: &str) -> Manifest {
    fs::write(
        root.join(MANIFEST_FILE_NAME),
        format!(
            "schema-version = 1\n[package]\nname = 'demo'\nversion = '0.2.0'\n\
             [build]\nkind = 'executable'\ncpp-standard = 20\n[dependencies]\n{dependencies}\n"
        ),
    )
    .unwrap();
    Manifest::read(root).expect("valid project manifest")
}

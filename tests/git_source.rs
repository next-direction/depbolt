use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Barrier;
use std::thread;

use depbolt::git_source;
use depbolt::git_source::cache::{self, Acquisition};
use depbolt::lockfile::{LOCKFILE_FILE_NAME, Lockfile};
use depbolt::manifest::{Dependency, GitReference, MANIFEST_FILE_NAME, Manifest};
use depbolt::project;
use tempfile::TempDir;

#[test]
fn resolves_a_moved_tag_and_a_same_named_branch_independently() {
    let repository = repository("sha1");
    let path = repository.path();
    let first = commit(path, "first");
    git(path, &["tag", "--no-sign", "-a", "v1", "-m", "version one"]);
    let second = commit(path, "second");
    git(path, &["branch", "v1"]);

    let tag = GitReference::Tag("v1".into());
    let branch = GitReference::Branch("v1".into());
    let pinned = git_source::resolve_commit(path, "demo-core", &tag).unwrap();
    assert_eq!(pinned, first);
    assert_eq!(
        git_source::resolve_commit(path, "demo-core", &branch).unwrap(),
        second
    );

    git(path, &["tag", "--no-sign", "-f", "v1", &second]);
    assert_eq!(
        git_source::resolve_commit(path, "demo-core", &tag).unwrap(),
        second
    );
    let pinned_reference = GitReference::Commit(pinned.to_ascii_uppercase());
    assert_eq!(
        git_source::resolve_commit(path, "demo-core", &pinned_reference).unwrap(),
        first
    );
}

#[test]
fn rejects_missing_refs_and_revision_expressions() {
    let repository = repository("sha1");
    let path = repository.path();
    let commit = commit(path, "first");
    git(path, &["tag", "--no-sign", "v1"]);

    for reference in [
        GitReference::Branch("v1".into()),
        GitReference::Tag("main".into()),
        GitReference::Tag("v1^{commit}".into()),
        GitReference::Branch("main~0".into()),
        GitReference::Commit(commit[..12].into()),
        GitReference::Commit("0".repeat(39) + "1"),
    ] {
        let error = git_source::resolve_commit(path, "demo-core", &reference)
            .expect_err("the requested reference must fail");
        let diagnostic = error.to_string();
        assert!(diagnostic.contains("demo-core"), "{diagnostic}");
        assert!(
            diagnostic.contains(&format!("{reference:?}")),
            "{diagnostic}"
        );
    }
}

#[test]
fn rejects_non_commit_objects_as_explicit_commits() {
    let repository = repository("sha1");
    let path = repository.path();
    commit(path, "first");
    git(path, &["tag", "--no-sign", "-a", "v1", "-m", "version one"]);
    let tag_id = git(path, &["rev-parse", "refs/tags/v1"]);
    let tree_id = git(path, &["rev-parse", "HEAD^{tree}"]);
    git(path, &["tag", "--no-sign", "tree-only", &tree_id]);

    for reference in [
        GitReference::Commit(tag_id),
        GitReference::Commit(tree_id),
        GitReference::Tag("tree-only".into()),
    ] {
        assert!(git_source::resolve_commit(path, "demo-core", &reference).is_err());
    }
}

#[test]
fn resolves_a_full_sha256_id_from_a_bare_repository() {
    let repository = repository("sha256");
    let expected = commit(repository.path(), "first");
    let scratch = tempfile::tempdir().unwrap();
    let bare = scratch.path().join("bare.git");
    let output = Command::new("git")
        .args([
            "-c",
            "protocol.file.allow=always",
            "clone",
            "--quiet",
            "--bare",
            "--",
        ])
        .arg(repository.path())
        .arg(&bare)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    assert_eq!(expected.len(), 64);
    let branch = GitReference::Branch("main".into());
    assert_eq!(
        git_source::resolve_commit(&bare, "demo-core", &branch).unwrap(),
        expected
    );
    let full = GitReference::Commit(expected.clone());
    assert_eq!(
        git_source::resolve_commit(&bare, "demo-core", &full).unwrap(),
        expected
    );
    let abbreviated = GitReference::Commit(expected[..40].into());
    assert!(git_source::resolve_commit(&bare, "demo-core", &abbreviated).is_err());
}

#[test]
fn a_non_repository_subdirectory_does_not_resolve_from_its_parent() {
    let repository = repository("sha1");
    commit(repository.path(), "first");
    let subdirectory = repository.path().join("unrelated");
    std::fs::create_dir(&subdirectory).unwrap();
    let branch = GitReference::Branch("main".into());
    assert!(git_source::resolve_commit(&subdirectory, "demo-core", &branch).is_err());
}

#[test]
fn package_manifest_is_read_from_the_pinned_commit_in_the_cache() {
    for object_format in ["sha1", "sha256"] {
        let source = repository(object_format);
        let path = source.path();
        let scratch = tempfile::tempdir().unwrap();
        let cache_root = scratch.path().join("cache");
        let leaf = commit(path, "no manifest");
        let child_commit = "a".repeat(40);
        let requirements = format!(
            "[dependencies]\njson-lib = {{ git = '../json-lib', commit = '{child_commit}' }}\n"
        );
        fs::write(
            path.join(MANIFEST_FILE_NAME),
            package_manifest("demo-storage", &requirements),
        )
        .unwrap();
        git(path, &["add", "--", MANIFEST_FILE_NAME]);
        let first = commit(path, "manifest with dependency");
        fs::write(
            path.join(MANIFEST_FILE_NAME),
            package_manifest("demo-storage", ""),
        )
        .unwrap();
        git(path, &["add", "--", MANIFEST_FILE_NAME]);
        let second = commit(path, "manifest without dependency");
        fs::write(path.join(MANIFEST_FILE_NAME), "invalid dirty working tree").unwrap();

        let cached =
            cache::ensure_local_commit(&cache_root, path, &first, Acquisition::AllowLocal).unwrap();
        cache::ensure_local_commit(&cache_root, path, &second, Acquisition::AllowLocal).unwrap();
        cache::ensure_local_commit(&cache_root, path, &leaf, Acquisition::AllowLocal).unwrap();
        fs::rename(path, scratch.path().join("moved-source")).unwrap();

        let manifest = git_source::read_package_manifest(&cached, "demo-storage", &first)
            .unwrap()
            .expect("pinned manifest");
        let Dependency::Git(dependency) = &manifest.dependencies["json-lib"] else {
            panic!("expected Git dependency")
        };
        assert_eq!(dependency.git, "../json-lib");
        assert_eq!(dependency.reference, GitReference::Commit(child_commit));
        let manifest = git_source::read_package_manifest(&cached, "demo-storage", &second)
            .unwrap()
            .expect("new manifest");
        assert!(manifest.dependencies.is_empty());
        assert!(
            git_source::read_package_manifest(&cached, "demo-storage", &leaf)
                .unwrap()
                .is_none()
        );
        assert!(
            git_source::read_package_manifest(&cached, "demo-storage", &"0".repeat(first.len()))
                .is_err()
        );
        assert!(git_source::read_package_manifest(&cached, "demo-storage", "HEAD").is_err());
    }
}

#[test]
fn package_manifest_rejects_invalid_contents_and_moving_requirements() {
    let source = repository("sha1");
    let path = source.path();
    let file = path.join(MANIFEST_FILE_NAME);
    for (input, reason) in [
        (
            package_manifest("another-name", "").into_bytes(),
            "package.name",
        ),
        (
            package_manifest(
                "demo-storage",
                "[dependencies]\njson-lib = { git = '../json-lib', tag = 'v1' }\n",
            )
            .into_bytes(),
            "exact commit",
        ),
        (
            package_manifest(
                "demo-storage",
                "[dependencies]\njson-lib = { git = '../json-lib', branch = 'main' }\n",
            )
            .into_bytes(),
            "exact commit",
        ),
        (
            package_manifest(
                "demo-storage",
                "[dependencies]\njson-lib = { git = '../json-lib', commit = 'abc' }\n",
            )
            .into_bytes(),
            "dependencies.json-lib.commit",
        ),
        (b"invalid = [".to_vec(), "depbolt.toml"),
        (vec![0xff], "UTF-8"),
    ] {
        fs::write(&file, input).unwrap();
        git(path, &["add", "--", MANIFEST_FILE_NAME]);
        let id = commit(path, "invalid manifest");
        let error = git_source::read_package_manifest(path, "demo-storage", &id)
            .expect_err("invalid package manifest")
            .to_string();
        assert!(
            error.contains(reason) && error.contains(&id) && error.contains("demo-storage"),
            "{error}"
        );
    }
}

#[test]
fn package_manifest_rejects_non_regular_tree_entries() {
    let source = repository("sha1");
    let path = source.path();
    let file = path.join(MANIFEST_FILE_NAME);
    let first = commit(path, "initial commit");
    std::os::unix::fs::symlink("other.toml", &file).unwrap();
    git(path, &["add", "--", MANIFEST_FILE_NAME]);
    let symlink = commit(path, "symlink manifest");
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    fs::write(file.join("nested.toml"), "example").unwrap();
    git(path, &["add", "--", MANIFEST_FILE_NAME]);
    let directory = commit(path, "directory manifest");
    git(path, &["rm", "-r", "--", MANIFEST_FILE_NAME]);
    git(
        path,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{first},{MANIFEST_FILE_NAME}"),
        ],
    );
    let gitlink = commit(path, "gitlink manifest");
    for id in [symlink, directory, gitlink] {
        let error = git_source::read_package_manifest(path, "demo-storage", &id)
            .expect_err("non-regular manifest")
            .to_string();
        assert!(error.contains("regular file"), "{error}");
    }
}

#[test]
fn dependency_graph_reuses_shared_commits_and_preserves_edges() {
    let scratch = tempfile::tempdir().unwrap();
    let base = scratch.path();
    let json = graph_repository(&base.join("libs/json"));
    let storage = graph_repository(&base.join("libs/storage"));
    let config = graph_repository(&base.join("other/config"));
    let root = base.join("app");
    fs::create_dir(&root).unwrap();
    let cache_home = base.join("cache");
    let cache_root = cache_home.join("depbolt");
    let json_id = commit(&json, "json leaf");
    let storage_id = commit_package(
        &storage,
        "demo-storage",
        &format!("[dependencies]\njson-lib = {{ git = '../json', commit = '{json_id}' }}\n"),
    );
    let config_id = commit_package(
        &config,
        "demo-config",
        &format!(
            "[dependencies]\njson-lib = {{ git = '../../libs/./json', commit = '{}' }}\n",
            json_id.to_ascii_uppercase()
        ),
    );
    git(&storage, &["tag", "--no-sign", "v1", &storage_id]);
    fs::write(root.join(MANIFEST_FILE_NAME), package_manifest("app", &format!(
        "[dependencies]\ndemo-storage = {{ git = '../libs/storage', tag = 'v1' }}\ndemo-config = {{ git = '../other/config', commit = '{config_id}' }}\n"
    ))).unwrap();
    let project = project::find_project(&root).unwrap();
    let resolve = || {
        project::resolve_dependency_graph(
            &project,
            &cache_root,
            project::UpdateSources::LocalAndHttps,
        )
        .unwrap()
    };
    let graph = resolve();
    assert_eq!(graph.len(), 3);
    assert_eq!(graph["demo-storage"].dependencies, ["json-lib"]);
    assert_eq!(graph["demo-config"].dependencies, ["json-lib"]);
    assert_eq!(graph["json-lib"].source.location(), "../libs/json");
    assert_eq!(graph["json-lib"].source.commit().unwrap(), json_id);
    assert!(graph["json-lib"].dependencies.is_empty());
    assert_pin(&graph["json-lib"].directory, &json_id);
    // Both parents continue to work when their shared exact dependency is only cached.
    fs::rename(&json, base.join("moved-json")).unwrap();
    assert_eq!(resolve(), graph);
    assert!(!root.join(LOCKFILE_FILE_NAME).exists());

    // Upgrade the old direct resolution and round-trip the real graph without cache paths.
    let direct = std::collections::BTreeMap::from([
        ("demo-config".into(), config_id),
        ("demo-storage".into(), storage_id),
    ]);
    Lockfile::write_resolved(&root, &project.manifest, &direct).unwrap();
    let legacy_error =
        project::locked_sources(&root, &cache_root, project::LockedSourceAccess::Offline)
            .unwrap_err();
    assert!(matches!(
        legacy_error,
        project::LockedSourceError::GraphMismatch { .. }
    ));
    assert!(legacy_error.to_string().contains("run update"));
    let output = Command::new(env!("CARGO_BIN_EXE_depbolt"))
        .current_dir(&root)
        .env("XDG_CACHE_HOME", &cache_home)
        .arg("update")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let path = root.join(LOCKFILE_FILE_NAME);
    let contents = fs::read_to_string(&path).unwrap();
    assert!(contents.starts_with("schema-version = 2"));
    assert!(!contents.contains(cache_root.to_str().unwrap()));
    assert!(
        contents.find("[dependencies.demo-config]").unwrap()
            < contents.find("[packages.demo-storage]").unwrap()
    );
    assert!(
        contents.find("[packages.demo-storage]").unwrap()
            < contents.find("[packages.json-lib]").unwrap()
    );
    let lock = Lockfile::read(&root).unwrap().unwrap();
    lock.check_manifest(&project.manifest).unwrap();
    for (name, package) in &graph {
        let locked = &lock.packages()[name];
        assert_eq!(locked.source, package.source);
        assert_eq!(locked.dependencies, package.dependencies);
    }
    Lockfile::write_graph(&root, &project.manifest, &graph).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), contents);
    let locked =
        project::locked_sources(&root, &cache_root, project::LockedSourceAccess::Offline).unwrap();
    for (name, package) in &graph {
        assert_eq!(
            locked[name].source.commit().unwrap(),
            package.source.commit().unwrap()
        );
        assert_eq!(locked[name].directory, package.directory);
        assert_eq!(locked[name].dependencies, package.dependencies);
    }
    let empty_cache = base.join("empty-cache");
    // Populate only the direct parents to exercise a transitive cache miss.
    for (source, name) in [(&storage, "demo-storage"), (&config, "demo-config")] {
        cache::ensure_local_commit(
            &empty_cache,
            source,
            graph[name].source.commit().unwrap(),
            Acquisition::AllowLocal,
        )
        .unwrap();
    }
    let error = project::locked_sources(&root, &empty_cache, project::LockedSourceAccess::Offline)
        .unwrap_err();
    let diagnostic = error.to_string();
    assert!(
        diagnostic.contains("json-lib")
            && diagnostic.contains(&json_id)
            && diagnostic.contains("offline"),
        "{diagnostic}"
    );
    fs::rename(base.join("moved-json"), &json).unwrap();
    let fetched =
        project::locked_sources(&root, &empty_cache, project::LockedSourceAccess::AllowFetch)
            .unwrap();
    assert_eq!(fetched["json-lib"].source.commit().unwrap(), json_id);
    assert_eq!(fs::read_to_string(&path).unwrap(), contents);

    // Structurally valid but falsified metadata must fail before acquiring the child.
    let mut missing_edge: toml_edit::DocumentMut = contents.parse().unwrap();
    let packages = missing_edge["packages"].as_table_mut().unwrap();
    packages.remove("json-lib");
    for name in ["demo-config", "demo-storage"] {
        packages[name]["dependencies"] = toml_edit::value(toml_edit::Array::new());
    }
    for altered in [
        contents.replace(&json_id, &"0".repeat(40)),
        contents.replace("../libs/json", "../libs/other-json"),
        missing_edge.to_string(),
    ] {
        fs::write(&path, &altered).unwrap();
        assert!(Lockfile::read(&root).is_ok(), "invalid fixture: {altered}");
        let error =
            project::locked_sources(&root, &cache_root, project::LockedSourceAccess::Offline)
                .unwrap_err();
        assert!(
            matches!(error, project::LockedSourceError::GraphMismatch { .. }),
            "{error}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), altered);
    }
    fs::write(&path, &contents).unwrap();

    // A moved tag that introduces a conflicting child must leave the usable lock intact.
    let new_json = commit(&json, "second json commit");
    let new_storage = commit_package(
        &storage,
        "demo-storage",
        &format!("[dependencies]\njson-lib = {{ git = '../json', commit = '{new_json}' }}\n"),
    );
    git(&storage, &["tag", "--no-sign", "-f", "v1", &new_storage]);
    let failed = Command::new(env!("CARGO_BIN_EXE_depbolt"))
        .current_dir(&root)
        .env("XDG_CACHE_HOME", &cache_home)
        .arg("update")
        .output()
        .unwrap();
    let diagnostic = String::from_utf8_lossy(&failed.stderr);
    assert_eq!(failed.status.code(), Some(1));
    assert!(
        diagnostic.contains("version conflict")
            && diagnostic.contains("app -> demo-config -> json-lib")
            && diagnostic.contains("app -> demo-storage -> json-lib"),
        "{diagnostic}"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), contents);
    let locked =
        project::locked_sources(&root, &cache_root, project::LockedSourceAccess::Offline).unwrap();
    assert_eq!(locked["json-lib"].source.commit().unwrap(), json_id);
    assert_eq!(
        locked["demo-storage"].source.commit().unwrap(),
        graph["demo-storage"].source.commit().unwrap()
    );

    let mut invalid = graph;
    invalid.get_mut("json-lib").unwrap().dependencies = vec!["demo-storage".into()];
    let error = Lockfile::write_graph(&root, &project.manifest, &invalid).unwrap_err();
    assert!(error.to_string().contains("dependency cycle"), "{error}");
    assert_eq!(fs::read_to_string(&path).unwrap(), contents);
    invalid.get_mut("json-lib").unwrap().dependencies.clear();
    fs::write(root.join(MANIFEST_FILE_NAME), package_manifest("app", "")).unwrap();
    let error = Lockfile::write_graph(&root, &project.manifest, &invalid).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("resolution does not match the current manifest"),
        "{error}"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), contents);
}

#[test]
fn dependency_graph_reports_conflicting_requirement_paths() {
    let scratch = tempfile::tempdir().unwrap();
    let base = scratch.path();
    let json = graph_repository(&base.join("json"));
    let other_json = graph_repository(&base.join("other-json"));
    let a = graph_repository(&base.join("a"));
    let b = graph_repository(&base.join("b"));
    let root = base.join("app");
    fs::create_dir(&root).unwrap();
    let first = commit_version(&json, "first");
    let second = commit_version(&json, "second");
    let other = commit(&other_json, "other repository");
    let a_id = commit_package(
        &a,
        "a",
        &format!("[dependencies]\njson-lib = {{ git = '../json', commit = '{first}' }}\n"),
    );
    for (name, location, id, reason) in [
        ("json-lib", "../json", &second, "version conflict"),
        ("json-lib", "../other-json", &other, "name conflict"),
        ("alias", "../json", &first, "alias conflict"),
    ] {
        let b_id = commit_package(
            &b,
            "b",
            &format!("[dependencies]\n{name} = {{ git = '{location}', commit = '{id}' }}\n"),
        );
        fs::write(root.join(MANIFEST_FILE_NAME), package_manifest("app", &format!("[dependencies]\na = {{ git = '../a', commit = '{a_id}' }}\nb = {{ git = '../b', commit = '{b_id}' }}\n"))).unwrap();
        let project = project::find_project(&root).unwrap();
        let error = project::resolve_dependency_graph(
            &project,
            &base.join("cache"),
            project::UpdateSources::LocalAndHttps,
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains(reason)
                && error.contains("app -> a -> json-lib")
                && error.contains(&format!("app -> b -> {name}")),
            "{error}"
        );
        assert!(
            error.contains(&first)
                && error.contains(id)
                && error.contains("../json")
                && error.contains(location),
            "{error}"
        );
    }
}

#[test]
fn dependency_graph_checks_direct_selections_against_transitive_requirements() {
    let scratch = tempfile::tempdir().unwrap();
    let base = scratch.path();
    let json = graph_repository(&base.join("json"));
    let a = graph_repository(&base.join("a"));
    let root = base.join("app");
    fs::create_dir(&root).unwrap();
    let first = commit_version(&json, "first");
    let second = commit_version(&json, "second");
    let a_id = commit_package(
        &a,
        "a",
        &format!("[dependencies]\njson-lib = {{ git = '../json', commit = '{first}' }}\n"),
    );
    for selected in [&first, &second] {
        fs::write(root.join(MANIFEST_FILE_NAME), package_manifest("app", &format!("[dependencies]\na = {{ git = '../a', commit = '{a_id}' }}\njson-lib = {{ git = '../json', commit = '{selected}' }}\n"))).unwrap();
        let project = project::find_project(&root).unwrap();
        let result = project::resolve_dependency_graph(
            &project,
            &base.join("cache"),
            project::UpdateSources::LocalAndHttps,
        );
        if selected == &first {
            let graph = result.unwrap();
            assert_eq!(graph.len(), 2);
            assert_eq!(graph["a"].dependencies, ["json-lib"]);
        } else {
            let error = result.unwrap_err().to_string();
            assert!(
                error.contains("version conflict")
                    && error.contains("app -> json-lib")
                    && error.contains("app -> a -> json-lib"),
                "{error}"
            );
        }
    }
}

#[test]
fn dependency_graph_rejects_forbidden_transitive_requirements() {
    let scratch = tempfile::tempdir().unwrap();
    let base = scratch.path();
    let a = graph_repository(&base.join("a"));
    let root = base.join("app");
    fs::create_dir(&root).unwrap();
    let commit = "a".repeat(40);
    for (name, location, reason) in [
        ("app", "../app", "reserved root package name"),
        ("child", "https://example.invalid/repo", "HTTPS acquisition"),
        (
            "child",
            "file:///tmp/other",
            "expected a relative repository path",
        ),
        ("child", "/tmp/other", "expected a relative repository path"),
    ] {
        let a_id = commit_package(
            &a,
            "a",
            &format!("[dependencies]\n{name} = {{ git = '{location}', commit = '{commit}' }}\n"),
        );
        fs::write(
            root.join(MANIFEST_FILE_NAME),
            package_manifest(
                "app",
                &format!("[dependencies]\na = {{ git = '../a', commit = '{a_id}' }}\n"),
            ),
        )
        .unwrap();
        let project = project::find_project(&root).unwrap();
        let error = project::resolve_dependency_graph(
            &project,
            &base.join("cache"),
            project::UpdateSources::LocalOnly,
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains(reason) && error.contains(&format!("app -> a -> {name}")),
            "{error}"
        );
    }
}

fn graph_repository(path: &Path) -> PathBuf {
    fs::create_dir_all(path).unwrap();
    git(
        path,
        &["init", "--quiet", "-b", "main", "--object-format=sha1"],
    );
    fs::canonicalize(path).unwrap()
}

fn commit_package(path: &Path, name: &str, requirements: &str) -> String {
    fs::write(
        path.join(MANIFEST_FILE_NAME),
        package_manifest(name, requirements),
    )
    .unwrap();
    git(path, &["add", "--", MANIFEST_FILE_NAME]);
    commit(path, "package manifest")
}

fn package_manifest(name: &str, requirements: &str) -> String {
    format!(
        "schema-version = 1\n[package]\nname = '{name}'\nversion = '0.1.0'\n[build]\nkind = 'executable'\ncpp-standard = 20\n{requirements}"
    )
}

#[test]
fn two_projects_read_different_commits_from_one_cache_without_the_source() {
    let source = repository("sha1");
    let scratch = tempfile::tempdir().unwrap();
    let cache_root = scratch.path().join("cache");
    let first = commit_version(source.path(), "A");
    let second = commit_version(source.path(), "B");

    let cached =
        cache::ensure_local_commit(&cache_root, source.path(), &first, Acquisition::AllowLocal)
            .expect("initial local clone must succeed");
    assert_eq!(git(&cached, &["rev-parse", "--is-bare-repository"]), "true");
    fs::rename(source.path(), scratch.path().join("moved-source")).unwrap();
    assert!(!source.path().exists());

    for (project, id, expected, acquisition) in [
        ("project-a", &first, "A", Acquisition::Offline),
        ("project-b", &second, "B", Acquisition::AllowLocal),
    ] {
        let project_path = scratch.path().join(project);
        fs::create_dir(&project_path).unwrap();
        let entry = cache::ensure_local_commit(&cache_root, source.path(), id, acquisition)
            .expect("a cache hit must not require the source");
        assert_eq!(entry, cached, "both projects must share one repository");
        let git_dir = format!("--git-dir={}", entry.display());
        let file = format!("{id}:version.txt");
        assert_eq!(git(&project_path, &[&git_dir, "show", &file]), expected);
        assert_pin(&entry, id);
    }
}

#[test]
fn offline_misses_do_not_acquire_and_an_allowed_request_fetches_the_missing_commit() {
    let source = repository("sha1");
    let scratch = tempfile::tempdir().unwrap();
    let cache_root = scratch.path().join("cache");
    let first = commit(source.path(), "first");

    let request =
        |id, acquisition| cache::ensure_local_commit(&cache_root, source.path(), id, acquisition);
    let error =
        request(&first, Acquisition::Offline).expect_err("offline access must not create an entry");
    assert!(error.to_string().contains("no cache entry in offline mode"));
    assert!(!cache_root.exists());
    let cached = request(&first, Acquisition::AllowLocal).unwrap();
    let second = commit(source.path(), "second");

    let error = request(&second, Acquisition::Offline)
        .expect_err("offline access must not fetch a missing commit")
        .to_string();
    assert!(
        error.contains("commit unavailable in offline mode"),
        "{error}"
    );
    assert!(error.contains(&second), "{error}");
    assert!(
        error.contains(&source.path().display().to_string()),
        "{error}"
    );
    assert_eq!(request(&second, Acquisition::AllowLocal).unwrap(), cached);
    assert_eq!(request(&second, Acquisition::Offline).unwrap(), cached);
    assert_pin(&cached, &first);
    assert_pin(&cached, &second);
}

#[test]
fn a_failed_initial_acquisition_does_not_publish_a_repository() {
    let source = repository("sha1");
    let scratch = tempfile::tempdir().unwrap();
    let first = commit(source.path(), "first");
    let missing = "1234567890123456789012345678901234567890";
    let request = |id, acquisition| {
        cache::ensure_local_commit(scratch.path(), source.path(), id, acquisition)
    };

    request(missing, Acquisition::AllowLocal).expect_err("source does not contain this ID");
    let error = request(&first, Acquisition::Offline)
        .expect_err("the staged clone must not have been published");
    assert!(error.to_string().contains("no cache entry in offline mode"));
    let cached = request(&first, Acquisition::AllowLocal).unwrap();
    assert_pin(&cached, &first);
}

#[test]
fn simultaneous_acquisitions_publish_and_reuse_one_entry() {
    let source = repository("sha1");
    let scratch = tempfile::tempdir().unwrap();
    let id = commit(source.path(), "first");
    let start = Barrier::new(2);
    let request = || {
        start.wait();
        cache::ensure_local_commit(scratch.path(), source.path(), &id, Acquisition::AllowLocal)
            .expect("both requests must succeed even if they start together")
    };

    thread::scope(|scope| {
        let first = scope.spawn(request);
        let second = scope.spawn(request);
        let cached = first.join().unwrap();
        assert_eq!(cached, second.join().unwrap());
        assert_pin(&cached, &id);
        let entry = cached.parent().unwrap();
        assert_eq!(
            fs::read_dir(entry).unwrap().count(),
            2,
            "only lock and repository remain"
        );
    });
}

#[test]
fn cli_update_selects_the_cache_and_reports_the_lockfile_from_a_subdirectory() {
    let (scratch, root, source) = local_update_fixture("sha1");
    let id = commit_version(&source, "A");
    git(&source, &["tag", "--no-sign", "v1", &id]);
    let start = root.join("src");
    fs::create_dir(&start).unwrap();
    let home = scratch.path().join("home");
    let xdg = scratch.path().join("xdg");
    let fallback = home.join(".cache");
    for (xdg_setting, expected_base) in [
        (Some(xdg.as_path()), xdg.as_path()),
        (Some(Path::new("relative-cache")), fallback.as_path()),
        (None, fallback.as_path()),
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_depbolt"));
        command.current_dir(&start).env("HOME", &home).arg("update");
        if let Some(path) = xdg_setting {
            command.env("XDG_CACHE_HOME", path);
        } else {
            command.env_remove("XDG_CACHE_HOME");
        }
        let output = command.output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stderr.is_empty());
        assert_eq!(
            output.stdout,
            format!(
                "Updated lockfile {}\n",
                root.join(LOCKFILE_FILE_NAME).display()
            )
            .as_bytes()
        );
        let cached = cache::ensure_local_commit(
            &expected_base.join("depbolt"),
            &source,
            &id,
            Acquisition::Offline,
        )
        .expect("the CLI must pin the selected commit in the expected cache");
        assert_pin(&cached, &id);
        if expected_base == xdg {
            assert!(!fallback.exists(), "XDG must take priority over HOME");
        }
        assert!(!start.join("relative-cache").exists());
    }

    let path = root.join(LOCKFILE_FILE_NAME);
    let original = fs::read(&path).unwrap();
    git(&source, &["tag", "-d", "v1"]);
    let output = Command::new(env!("CARGO_BIN_EXE_depbolt"))
        .current_dir(&start)
        .env("XDG_CACHE_HOME", &xdg)
        .arg("update")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("demo-core") && error.contains("v1"),
        "{error}"
    );
    assert_eq!(fs::read(path).unwrap(), original);
}

#[test]
fn local_update_only_adopts_a_moved_tag_when_explicitly_called_again() {
    for object_format in ["sha1", "sha256"] {
        let (scratch, root, source) = local_update_fixture(object_format);
        let cache_root = scratch.path().join("cache");
        let start = root.join("src");
        fs::create_dir(&start).unwrap();
        let first = commit_version(&source, "A");
        git(&source, &["tag", "--no-sign", "v1", &first]);
        project::update_local_lockfile(&start, &cache_root).unwrap();

        let second = commit_version(&source, "B");
        git(&source, &["tag", "--no-sign", "-f", "v1", &second]);
        let locked = Lockfile::read(&root).unwrap().unwrap();
        locked
            .check_manifest(&Manifest::read(&root).unwrap())
            .unwrap();
        assert_eq!(locked.resolved_commit("demo-core"), Some(first.as_str()));

        project::update_local_lockfile(&start, &cache_root).unwrap();
        let updated = Lockfile::read(&root).unwrap().unwrap();
        updated
            .check_manifest(&Manifest::read(&root).unwrap())
            .unwrap();
        assert_eq!(updated.resolved_commit("demo-core"), Some(second.as_str()));

        fs::rename(&source, scratch.path().join("moved-source")).unwrap();
        let mut previous_repo = None;
        for (id, version) in [(&first, "A"), (&second, "B")] {
            let cached = cache::ensure_local_commit(&cache_root, &source, id, Acquisition::Offline)
                .expect("both selected commits must remain available without the source");
            assert_pin(&cached, id);
            assert_eq!(
                git(&cached, &["show", &format!("{id}:version.txt")]),
                version
            );
            if let Some(previous) = previous_repo.replace(cached.clone()) {
                assert_eq!(previous, cached);
            }
        }
    }
}

#[test]
fn locked_local_sources_use_the_old_commit_after_the_tag_moves_and_the_source_disappears() {
    for object_format in ["sha1", "sha256"] {
        let (scratch, root, source) = local_update_fixture(object_format);
        write_update_manifest(&root, "../unused/../source/.");
        let cache_root = scratch.path().join("cache");
        let first = commit_version(&source, "A");
        git(&source, &["tag", "--no-sign", "v1", &first]);
        project::update_local_lockfile(&root, &cache_root).unwrap();
        let path = root.join(LOCKFILE_FILE_NAME);
        let original = fs::read(&path).unwrap();
        let second = commit_version(&source, "B");
        git(&source, &["tag", "--no-sign", "-f", "v1", &second]);

        let empty_cache = scratch.path().join("empty-cache");
        let error =
            project::locked_local_sources(&root, &empty_cache, Acquisition::Offline).unwrap_err();
        assert!(
            matches!(error, project::LockedLocalError::Cache { .. }),
            "{error}"
        );
        let diagnostic = error.to_string();
        for expected in ["demo-core", &first, source.to_str().unwrap(), "offline"] {
            assert!(diagnostic.contains(expected), "{diagnostic}");
        }
        assert!(!empty_cache.exists());

        let reacquired =
            project::locked_local_sources(&root, &empty_cache, Acquisition::AllowLocal).unwrap();
        assert_eq!(reacquired["demo-core"].source.commit().unwrap(), first);
        assert_pin(&reacquired["demo-core"].directory, &first);

        fs::rename(&source, scratch.path().join("moved-source")).unwrap();
        let locked =
            project::locked_local_sources(&root, &cache_root, Acquisition::Offline).unwrap();
        let cached = &locked["demo-core"];
        assert_eq!(cached.source.commit().unwrap(), first);
        let shared =
            project::locked_sources(&root, &cache_root, project::LockedSourceAccess::Offline)
                .unwrap();
        assert_eq!(shared["demo-core"].directory, cached.directory);
        assert_eq!(
            shared["demo-core"].source.commit().unwrap(),
            cached.source.commit().unwrap()
        );
        assert_eq!(
            git(
                &cached.directory,
                &[
                    "show",
                    &format!("{}:version.txt", cached.source.commit().unwrap())
                ]
            ),
            "A"
        );
        assert_eq!(fs::read(path).unwrap(), original);
    }
}

#[test]
fn locked_local_sources_require_a_matching_lockfile_before_using_the_cache() {
    let (scratch, root, source) = local_update_fixture("sha1");
    let cache_root = scratch.path().join("cache");
    let missing =
        project::locked_local_sources(&root, &cache_root, Acquisition::AllowLocal).unwrap_err();
    assert!(
        matches!(missing, project::LockedLocalError::Missing(_)),
        "{missing}"
    );
    assert!(missing.to_string().contains("run update"));

    commit_version(&source, "A");
    git(&source, &["tag", "--no-sign", "v1"]);
    project::update_local_lockfile(&root, &scratch.path().join("update-cache")).unwrap();
    let path = root.join(LOCKFILE_FILE_NAME);
    let manifest_path = root.join(MANIFEST_FILE_NAME);
    let text = fs::read_to_string(&manifest_path).unwrap();
    let without_dependencies = text.split("[dependencies]").next().unwrap();
    fs::write(&manifest_path, without_dependencies).unwrap();
    let stale =
        project::locked_local_sources(&root, &cache_root, Acquisition::AllowLocal).unwrap_err();
    assert!(
        matches!(stale, project::LockedLocalError::Stale(_)),
        "{stale}"
    );
    assert!(stale.to_string().contains("run update"));

    fs::write(&path, "schema-version = 2\n[dependencies]\n").unwrap();
    let invalid =
        project::locked_local_sources(&root, &cache_root, Acquisition::AllowLocal).unwrap_err();
    assert!(
        matches!(invalid, project::LockedLocalError::Lockfile(_)),
        "{invalid}"
    );
    fs::remove_file(path).unwrap();
    assert!(
        project::locked_local_sources(&root, &cache_root, Acquisition::Offline)
            .unwrap()
            .is_empty()
    );
    assert!(!cache_root.exists());
}

#[test]
fn local_update_keeps_the_old_lockfile_when_one_dependency_fails() {
    let (scratch, root, source) = local_update_fixture("sha1");
    let cache_root = scratch.path().join("cache");
    let first = commit_version(&source, "A");
    git(&source, &["tag", "--no-sign", "v1", &first]);
    project::update_local_lockfile(&root, &cache_root).unwrap();
    let path = root.join(LOCKFILE_FILE_NAME);
    let original = fs::read(&path).unwrap();

    let second = commit_version(&source, "B");
    git(&source, &["tag", "--no-sign", "-f", "v1", &second]);
    let mut manifest = fs::read_to_string(root.join(MANIFEST_FILE_NAME)).unwrap();
    manifest.push_str("z-missing = { git = '../source', tag = 'nonexistent' }\n");
    fs::write(root.join(MANIFEST_FILE_NAME), manifest).unwrap();
    let error = project::update_local_lockfile(&root, &cache_root).unwrap_err();
    assert!(
        matches!(error, project::LocalUpdateError::Resolve(_)),
        "{error}"
    );
    assert!(error.to_string().contains("z-missing"), "{error}");
    assert_eq!(fs::read(path).unwrap(), original);
}

#[test]
fn local_update_rejects_nonlocal_locations_before_creating_a_cache() {
    let (scratch, root, _) = local_update_fixture("sha1");
    let cache_root = scratch.path().join("cache");
    for (location, message) in [
        ("https://example.invalid/core.git", "HTTPS acquisition"),
        (
            "git@example.invalid:core.git",
            "expected a relative repository path",
        ),
        ("file:///tmp/core", "expected a relative repository path"),
        ("/tmp/core", "expected a relative repository path"),
        (
            "https://user:placeholder@example.invalid/core.git",
            "must omit credentials",
        ),
    ] {
        write_update_manifest(&root, location);
        let error = project::update_local_lockfile(&root, &cache_root).unwrap_err();
        assert!(
            matches!(error, project::LocalUpdateError::Source { .. }),
            "{error}"
        );
        assert!(error.to_string().contains(message), "{error}");
        assert!(!error.to_string().contains("placeholder"));
        assert!(!cache_root.exists());
        assert!(!root.join(LOCKFILE_FILE_NAME).exists());
    }
}

#[test]
fn local_update_stops_before_acquisition_if_the_lockfile_is_invalid() {
    let (scratch, root, source) = local_update_fixture("sha1");
    let cache_root = scratch.path().join("cache");
    commit_version(&source, "A");
    git(&source, &["tag", "--no-sign", "v1"]);
    let path = root.join(LOCKFILE_FILE_NAME);
    let invalid = "schema-version = 2\n[dependencies]\n";
    fs::write(&path, invalid).unwrap();

    let error = project::update_local_lockfile(&root, &cache_root).unwrap_err();
    assert!(
        matches!(error, project::LocalUpdateError::Lockfile(_)),
        "{error}"
    );
    assert_eq!(fs::read_to_string(path).unwrap(), invalid);
    assert!(!cache_root.exists());
}

fn local_update_fixture(object_format: &str) -> (TempDir, PathBuf, PathBuf) {
    let scratch = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(scratch.path()).unwrap();
    let root = base.join("project");
    let source = base.join("source");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&source).unwrap();
    git(
        &source,
        &[
            "init",
            "--quiet",
            "-b",
            "main",
            "--object-format",
            object_format,
        ],
    );
    write_update_manifest(&root, "../source");
    (scratch, root, source)
}

fn write_update_manifest(root: &Path, location: &str) {
    fs::write(
        root.join(MANIFEST_FILE_NAME),
        format!(
            "schema-version = 1\n\n[package]\nname = 'demo'\nversion = '0.1.0'\n\n\
             [build]\nkind = 'executable'\ncpp-standard = 20\n\n\
             [dependencies]\ndemo-core = {{ git = '{location}', tag = 'v1' }}\n"
        ),
    )
    .unwrap();
}

fn assert_pin(repository: &Path, id: &str) {
    let pin = format!("refs/depbolt/commits/{id}");
    assert_eq!(git(repository, &["rev-parse", "--verify", &pin]), id);
}

fn commit_version(repository: &Path, version: &str) -> String {
    fs::write(repository.join("version.txt"), version).unwrap();
    git(repository, &["add", "--", "version.txt"]);
    commit(repository, version)
}

fn repository(object_format: &str) -> TempDir {
    let directory = tempfile::tempdir().unwrap();
    git(
        directory.path(),
        &[
            "init",
            "--quiet",
            "-b",
            "main",
            "--object-format",
            object_format,
        ],
    );
    directory
}

fn commit(path: &Path, message: &str) -> String {
    git(path, &["commit", "--quiet", "--allow-empty", "-m", message]);
    git(path, &["rev-parse", "HEAD"])
}

fn git(path: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(path)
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
        .expect("Git must be installed to run the resolution tests");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

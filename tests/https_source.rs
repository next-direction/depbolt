use std::env;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use depbolt::git_source::cache::{HttpsAcquisition, ensure_https_commit};
use depbolt::project::lockfile::Lockfile;
use depbolt::project::{self, LockedSourceAccess, LockedSourceError};

#[test]
#[ignore = "requires the loopback TLS fixture in tests/fixtures/https-git-cache.sh"]
fn rejects_untrusted_certificate() {
    let scratch = tempfile::tempdir().unwrap();
    let url = format!("{}/core.git", fixture("DEPBOLT_TEST_HTTPS_URL"));
    let commit = fixture("DEPBOLT_TEST_FIRST");
    let error = ensure_https_commit(scratch.path(), &url, &commit, HttpsAcquisition::AllowHttps)
        .unwrap_err();
    assert!(error.to_string().contains("failed with"), "{error}");
    assert!(
        requests().is_empty(),
        "the server should receive no HTTP request"
    );
}

#[test]
#[ignore = "requires the loopback TLS fixture in tests/fixtures/https-git-cache.sh"]
fn uses_https_cache_and_refuses_redirects() {
    let scratch = tempfile::tempdir().unwrap();
    let cache = scratch.path();
    let server = fixture("DEPBOLT_TEST_HTTPS_URL");
    let url = format!("{server}/core.git");
    let redirect = format!("{server}/redirect.git");
    let first = fixture("DEPBOLT_TEST_FIRST");
    let second = fixture("DEPBOLT_TEST_SECOND");

    assert!(ensure_https_commit(cache, &url, &first, HttpsAcquisition::Offline).is_err());
    assert!(requests().is_empty());
    assert!(ensure_https_commit(cache, &redirect, &first, HttpsAcquisition::AllowHttps).is_err());
    let redirect_requests = requests();
    assert!(redirect_requests.contains("/redirect.git/"));
    assert!(
        redirect_requests
            .lines()
            .all(|path| path.starts_with("/redirect.git/"))
    );
    let unpublished = fs::read_dir(cache.join("https-v1"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    assert!(!unpublished.path().join("source.git").exists());

    let repository = ensure_https_commit(cache, &url, &first, HttpsAcquisition::AllowHttps)
        .unwrap_or_else(|error| panic!("initial HTTPS acquisition failed: {error:?}"));
    assert!(repository.join("HEAD").is_file());
    let after_clone = requests();
    assert!(after_clone.contains("/core.git/"));
    for policy in [HttpsAcquisition::Offline, HttpsAcquisition::AllowHttps] {
        assert_eq!(
            ensure_https_commit(cache, &url, &first, policy).unwrap(),
            repository
        );
    }
    assert!(ensure_https_commit(cache, &url, &second, HttpsAcquisition::Offline).is_err());
    assert_eq!(requests(), after_clone);

    update_origin(&["update-ref", "refs/heads/main", &second]);
    update_origin(&["update-server-info"]);
    assert_eq!(
        ensure_https_commit(cache, &url, &second, HttpsAcquisition::AllowHttps)
            .unwrap_or_else(|error| panic!("HTTPS fetch failed: {error:?}")),
        repository
    );
    assert!(requests().len() > after_clone.len());
    let uppercase_scheme = url.replacen("https://", "HTTPS://", 1);
    assert_ne!(
        ensure_https_commit(
            cache,
            &uppercase_scheme,
            &second,
            HttpsAcquisition::AllowHttps
        )
        .unwrap_or_else(|error| panic!("HTTPS scheme matching failed: {error:?}")),
        repository
    );
}

#[test]
#[ignore = "requires the loopback TLS fixture in tests/fixtures/https-git-cache.sh"]
fn cli_update_refreshes_https_refs_and_preserves_the_previous_lock_on_failure() {
    let scratch = tempfile::tempdir().unwrap();
    let tagged = scratch.path().join("tagged");
    let branched = scratch.path().join("branched");
    let pinned = scratch.path().join("pinned");
    let cache = scratch.path().join("cache");
    let url = format!("{}/core.git", fixture("DEPBOLT_TEST_HTTPS_URL"));
    let first = fixture("DEPBOLT_TEST_FIRST");
    let second = fixture("DEPBOLT_TEST_SECOND");
    // Each project selects one package identity from the same shared source cache.
    for (root, requirement) in [
        (
            &tagged,
            format!("core = {{ git = {url:?}, tag = \"main\" }}\n"),
        ),
        (
            &branched,
            format!("core = {{ git = {url:?}, branch = \"main\" }}\n"),
        ),
        (
            &pinned,
            format!("core = {{ git = {url:?}, commit = {first:?} }}\n"),
        ),
    ] {
        fs::create_dir_all(root.join("src")).unwrap();
        write_update_manifest(root, &requirement);
    }
    update_origin(&["update-ref", "refs/heads/main", &first]);
    move_main_tag(&first);
    for root in [&tagged, &branched, &pinned] {
        let result = run_update(root, &cache);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let lock = Lockfile::read(root).unwrap().unwrap();
        assert_eq!(lock.schema_version(), 2);
        assert_eq!(lock.resolved_commit("core"), Some(first.as_str()));
    }
    move_main_tag(&second);
    let before = requests();

    for root in [&tagged, &branched, &pinned] {
        let path = root.join("depbolt.lock");
        let original = fs::read(&path).unwrap();
        let hit = update_with(root, &cache, &["--offline", "--locked"]);
        assert!(hit.status.success(), "{hit:?}");
        let miss = update_with(root, &scratch.path().join("empty"), &["--offline", "core"]);
        assert_eq!(miss.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&miss.stderr).contains("offline"));
        assert_eq!(fs::read(path).unwrap(), original);
    }

    assert_eq!(requests(), before, "offline updates contacted the server");
    let original = fs::read(tagged.join("depbolt.lock")).unwrap();
    let changed = update_with(&tagged, &cache, &["--locked"]);
    assert_eq!(changed.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&changed.stderr).contains("would change"));
    assert_eq!(fs::read(tagged.join("depbolt.lock")).unwrap(), original);
    assert!(requests().len() > before.len());

    for (root, expected) in [(&tagged, &second), (&branched, &first), (&pinned, &first)] {
        let result = run_update(root, &cache);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let lock = Lockfile::read(root).unwrap().unwrap();
        assert_eq!(lock.resolved_commit("core"), Some(expected.as_str()));
    }
    let repository = ensure_https_commit(
        &cache.join("depbolt"),
        &url,
        &first,
        HttpsAcquisition::Offline,
    )
    .unwrap();
    assert!(
        repository
            .join("refs/depbolt/commits")
            .join(&first)
            .is_file()
    );

    let previous = fs::read(tagged.join("depbolt.lock")).unwrap();
    update_origin(&["tag", "--delete", "main"]);
    update_origin(&["update-server-info"]);
    let failed = run_update(&tagged, &cache);
    assert_eq!(failed.status.code(), Some(1));
    let diagnostic = String::from_utf8_lossy(&failed.stderr);
    assert!(
        diagnostic.contains("core") && diagnostic.contains("refs/tags/main"),
        "{diagnostic}"
    );
    assert_eq!(fs::read(tagged.join("depbolt.lock")).unwrap(), previous);

    let before = requests();
    let result = run_update(&pinned, &cache);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        requests(),
        before,
        "a cached fixed commit should not make a request"
    );
}

#[test]
#[ignore = "requires the loopback TLS fixture in tests/fixtures/https-git-cache.sh"]
fn locked_projects_keep_their_https_commits_without_accessing_the_server() {
    let scratch = tempfile::tempdir().unwrap();
    let first_project = scratch.path().join("project-a");
    let second_project = scratch.path().join("project-b");
    let cache_base = scratch.path().join("cache");
    let cache = cache_base.join("depbolt");
    let empty_cache = scratch.path().join("empty-cache");
    let url = format!("{}/core.git", fixture("DEPBOLT_TEST_HTTPS_URL"));
    let first = fixture("DEPBOLT_TEST_FIRST");
    let second = fixture("DEPBOLT_TEST_SECOND");

    for root in [&first_project, &second_project] {
        fs::create_dir_all(root.join("src")).unwrap();
        write_update_manifest(
            root,
            &format!("core = {{ git = {url:?}, tag = \"main\" }}\n"),
        );
    }
    let before = requests();
    let missing_lock =
        project::locked_sources(&first_project, &cache, LockedSourceAccess::AllowFetch)
            .unwrap_err();
    assert!(matches!(missing_lock, LockedSourceError::Missing(_)));
    assert_eq!(requests(), before);
    assert!(!cache.exists());

    for (root, commit) in [(&first_project, &first), (&second_project, &second)] {
        move_main_tag(commit);
        let result = run_update(root, &cache_base);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    let original_lock = fs::read(first_project.join("depbolt.lock")).unwrap();
    let before = requests();
    let old_sources = project::locked_sources(
        &first_project.join("src"),
        &cache,
        LockedSourceAccess::Offline,
    )
    .unwrap();
    let current_sources =
        project::locked_sources(&second_project, &cache, LockedSourceAccess::Offline).unwrap();
    assert_eq!(old_sources["core"].source.commit().unwrap(), first);
    assert_eq!(current_sources["core"].source.commit().unwrap(), second);
    assert_eq!(
        old_sources["core"].directory,
        current_sources["core"].directory
    );
    assert_eq!(requests(), before);

    let missing_source =
        project::locked_sources(&first_project, &empty_cache, LockedSourceAccess::Offline)
            .unwrap_err();
    assert!(matches!(missing_source, LockedSourceError::Cache { .. }));
    let diagnostic = missing_source.to_string();
    for expected in ["core", "offline", &url, &first] {
        assert!(diagnostic.contains(expected), "{diagnostic}");
    }
    assert_eq!(requests(), before);
    assert!(!empty_cache.exists());

    let fetched =
        project::locked_sources(&first_project, &empty_cache, LockedSourceAccess::AllowFetch)
            .unwrap();
    assert_eq!(fetched["core"].source.commit().unwrap(), first);
    assert!(requests().len() > before.len());
    assert_eq!(
        fs::read(first_project.join("depbolt.lock")).unwrap(),
        original_lock
    );
}

#[test]
#[ignore = "requires the loopback TLS fixture in tests/fixtures/https-git-cache.sh"]
fn dependency_graph_resolves_https_children() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    let cache_base = scratch.path().join("cache");
    let cache = cache_base.join("depbolt");
    fs::create_dir_all(root.join("src")).unwrap();
    let server = fixture("DEPBOLT_TEST_HTTPS_URL");
    let parent = fixture("DEPBOLT_TEST_PARENT");
    let core = fixture("DEPBOLT_TEST_FIRST");
    let parent_url = format!("{server}/parent.git");
    write_update_manifest(
        &root,
        &format!("parent = {{ git = {parent_url:?}, commit = {parent:?} }}\n"),
    );
    let project = project::find_project(&root).unwrap();
    let before = requests();
    let result = run_update(&root, &cache_base);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let lock = Lockfile::read(&root).unwrap().unwrap();
    assert_eq!(lock.schema_version(), 2);
    assert_eq!(lock.packages()["parent"].dependencies, ["core"]);
    assert_eq!(lock.packages()["core"].source.commit().unwrap(), core);
    let original = fs::read(root.join("depbolt.lock")).unwrap();
    let graph =
        project::resolve_dependency_graph(&project, &cache, project::UpdateSources::LocalAndHttps)
            .unwrap();
    assert_eq!(graph.len(), 2);
    assert_eq!(graph["parent"].dependencies, ["core"]);
    assert_eq!(graph["core"].source.commit().unwrap(), core);
    assert_eq!(
        graph["core"].source.location(),
        format!("{server}/core.git")
    );
    let after = requests();
    let acquired = &after[before.len()..];
    assert!(acquired.contains("/parent.git/") && acquired.contains("/core.git/"));
    assert_eq!(
        project::resolve_dependency_graph(&project, &cache, project::UpdateSources::LocalAndHttps)
            .unwrap(),
        graph
    );
    assert_eq!(requests(), after);

    let locked = project::locked_sources(&root, &cache, LockedSourceAccess::Offline).unwrap();
    assert_eq!(locked["parent"].dependencies, ["core"]);
    assert_eq!(locked["core"].source.commit().unwrap(), core);
    assert_eq!(requests(), after);
    let empty_cache = scratch.path().join("empty-cache");
    ensure_https_commit(
        &empty_cache,
        &parent_url,
        &parent,
        HttpsAcquisition::AllowHttps,
    )
    .unwrap();
    let before = requests();
    let error =
        project::resolve_dependency_graph(&project, &empty_cache, project::UpdateSources::Offline)
            .unwrap_err();
    assert!(error.to_string().contains("offline"), "{error}");
    assert!(error.to_string().contains("core"), "{error}");
    assert_eq!(requests(), before);

    let error =
        project::locked_sources(&root, &empty_cache, LockedSourceAccess::Offline).unwrap_err();
    let diagnostic = error.to_string();
    assert!(
        diagnostic.contains("core") && diagnostic.contains(&core) && diagnostic.contains("offline"),
        "{diagnostic}"
    );
    assert_eq!(requests(), before);
    let fetched =
        project::locked_sources(&root, &empty_cache, LockedSourceAccess::AllowFetch).unwrap();
    assert_eq!(fetched["core"].source.commit().unwrap(), core);
    assert!(requests().len() > before.len());
    assert_eq!(fs::read(root.join("depbolt.lock")).unwrap(), original);

    let invalid = fixture("DEPBOLT_TEST_PARENT_INVALID");
    write_update_manifest(
        &root,
        &format!("parent = {{ git = {parent_url:?}, commit = {invalid:?} }}\n"),
    );
    let result = run_update(&root, &cache_base);
    assert_eq!(result.status.code(), Some(1));
    let error = String::from_utf8_lossy(&result.stderr);
    assert_eq!(fs::read(root.join("depbolt.lock")).unwrap(), original);
    assert!(
        error.contains("test-project -> parent -> local-child")
            && error.contains("only require HTTPS"),
        "{error}"
    );
    assert!(!cache.join("local-v1").exists());
}

fn run_update(project: &Path, cache: &Path) -> Output {
    update_with(project, cache, &[])
}

fn update_with(project: &Path, cache: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_depbolt"))
        .arg("update")
        .args(args)
        .current_dir(project.join("src"))
        .env("XDG_CACHE_HOME", cache)
        .output()
        .unwrap()
}

fn write_update_manifest(project: &Path, dependencies: &str) {
    fs::write(
        project.join("depbolt.toml"),
        format!(
            "schema-version = 1\n[package]\nname = \"test-project\"\nversion = \"0.1.0\"\n\
         [build]\nkind = \"executable\"\ncpp-standard = 20\n[dependencies]\n{dependencies}"
        ),
    )
    .unwrap();
}

fn move_main_tag(commit: &str) {
    update_origin(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "tag",
        "--no-sign",
        "--annotate",
        "--force",
        "main",
        "-m",
        "Fixture tag",
        commit,
    ]);
    update_origin(&["update-server-info"]);
}

fn fixture(name: &str) -> String {
    env::var(name).expect("run tests/fixtures/https-git-cache.sh to set up the HTTPS fixture")
}

fn requests() -> String {
    fs::read_to_string(fixture("DEPBOLT_TEST_REQUESTS")).expect("read TLS fixture requests")
}

fn update_origin(args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(fixture("DEPBOLT_TEST_REPOSITORY"))
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} failed: {status}");
}

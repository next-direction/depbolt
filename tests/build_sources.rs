use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::Command;

use depbolt::build::sources;
use depbolt::process;
use depbolt::project::{self, LockedSourceAccess, PackageSource};

fn git(repository: &Path, args: &[&str]) -> String {
    let output = process::run(
        Command::new("git")
            .current_dir(repository)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "commit.gpgSign=false",
                "-c",
                "core.fileMode=true",
            ])
            .args(args),
    )
    .unwrap_or_else(|error| panic!("git {args:?}: {error:?}"));
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn package(directory: &Path, name: &str, requirements: &str) {
    fs::create_dir_all(directory).unwrap();
    fs::write(directory.join("depbolt.toml"), format!(
        "schema-version = 1\n[package]\nname = '{name}'\nversion = '0.1.0'\n[build]\nkind = 'header-only'\ncpp-standard = 20\ninclude-dir = 'include'\n[dependencies]\n{requirements}\n"
    )).unwrap();
}

fn repository(directory: &Path, name: &str, object_format: &str) {
    package(directory, name, "");
    git(
        directory,
        &[
            "init",
            "--quiet",
            "-b",
            "main",
            "--template=",
            &format!("--object-format={object_format}"),
        ],
    );
}

fn commit(directory: &Path, message: &str) -> String {
    git(directory, &["add", "--all"]);
    git(directory, &["commit", "--quiet", "-m", message]);
    git(directory, &["rev-parse", "HEAD"])
}

#[test]
fn prepares_locked_git_trees_and_live_path_sources_without_contacting_origins() {
    for object_format in ["sha1", "sha256"] {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("app");
        let origin = scratch.path().join("git-lib");
        let local = scratch.path().join("local-lib");
        let cache = scratch.path().join("cache");
        let work = scratch.path().join("work");
        fs::create_dir(&work).unwrap();

        repository(&origin, "git-lib", object_format);
        fs::create_dir(origin.join("include")).unwrap();
        let header = origin.join("include/value.hpp");
        fs::write(&header, b"#define VALUE 1\n").unwrap();
        fs::write(
            origin.join(".gitattributes"),
            "include/value.hpp export-ignore\n",
        )
        .unwrap();
        let script = origin.join("script.sh");
        fs::write(&script, b"#!/bin/sh\nexit 99\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        symlink("include/value.hpp", origin.join("header-link")).unwrap();
        fs::write(scratch.path().join("outside.txt"), "preserve me").unwrap();
        symlink("../../../outside.txt", origin.join("external-link")).unwrap();
        let unusual_name = OsStr::from_bytes(b"with space\tand\nnewline\xff");
        fs::write(origin.join(unusual_name), [0, 0xff, 1]).unwrap();
        let selected = commit(&origin, "first version");
        git(&origin, &["tag", "v1"]);

        package(
            &local,
            "local-lib",
            &format!("git-lib = {{ git = '../git-lib', commit = '{selected}' }}"),
        );
        fs::write(local.join("value.txt"), "old").unwrap();
        package(
            &root,
            "app",
            "git-lib = { git = '../git-lib', tag = 'v1' }\nlocal-lib = { path = '../local-lib' }",
        );
        project::update_local_lockfile(&root, &cache).unwrap();
        let lockfile = fs::read(root.join("depbolt.lock")).unwrap();

        fs::write(&header, b"#define VALUE 2\n").unwrap();
        commit(&origin, "second version");
        git(&origin, &["tag", "-f", "v1"]);
        fs::write(origin.join("untracked.txt"), "untracked").unwrap();
        fs::rename(&origin, scratch.path().join("moved-origin")).unwrap();
        fs::write(local.join("value.txt"), "new").unwrap();

        let prepared =
            sources::prepare_locked_sources(&root, &cache, &work, LockedSourceAccess::Offline)
                .unwrap();
        assert_eq!(prepared.packages().len(), 2);
        let git = &prepared.packages()["git-lib"];
        let path = &prepared.packages()["local-lib"];
        assert_eq!(git.source.commit(), Some(selected.as_str()));
        assert_eq!(git.directory, prepared.snapshot_directory().join("git-lib"));
        assert_eq!(path.source, PackageSource::Path("../local-lib".into()));
        assert_eq!(path.directory, local);
        assert_eq!(path.dependencies, vec!["git-lib"]);
        assert_eq!(
            fs::read_to_string(path.directory.join("value.txt")).unwrap(),
            "new"
        );
        assert_eq!(
            fs::read(git.directory.join("include/value.hpp")).unwrap(),
            b"#define VALUE 1\n"
        );
        assert_eq!(
            fs::read(git.directory.join(unusual_name)).unwrap(),
            [0, 0xff, 1]
        );
        assert_eq!(
            fs::read_link(git.directory.join("header-link")).unwrap(),
            Path::new("include/value.hpp")
        );
        assert_eq!(
            fs::read_link(git.directory.join("external-link")).unwrap(),
            Path::new("../../../outside.txt")
        );
        assert_eq!(
            fs::metadata(git.directory.join("script.sh"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o755
        );
        assert!(!git.directory.join(".git").exists());
        assert!(!git.directory.join("untracked.txt").exists());
        assert_eq!(fs::read(root.join("depbolt.lock")).unwrap(), lockfile);

        fs::write(
            git.directory.join("include/value.hpp"),
            "modified temporary copy",
        )
        .unwrap();
        let second =
            sources::prepare_locked_sources(&root, &cache, &work, LockedSourceAccess::Offline)
                .unwrap();
        assert_ne!(prepared.snapshot_directory(), second.snapshot_directory());
        assert_eq!(
            fs::read(
                second.packages()["git-lib"]
                    .directory
                    .join("include/value.hpp")
            )
            .unwrap(),
            b"#define VALUE 1\n"
        );
        fs::write(local.join("value.txt"), "still live").unwrap();
        assert_eq!(
            fs::read_to_string(path.directory.join("value.txt")).unwrap(),
            "still live"
        );

        drop(prepared);
        drop(second);
        assert_eq!(fs::read_dir(&work).unwrap().count(), 0);
        assert!(local.join("value.txt").exists());
        assert_eq!(
            fs::read_to_string(scratch.path().join("outside.txt")).unwrap(),
            "preserve me"
        );
    }
}

#[test]
fn rejects_missing_offline_sources_and_cleans_failed_preparations() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("app");
    let origin = scratch.path().join("git-lib");
    let cache = scratch.path().join("cache");
    let valid = scratch.path().join("a-valid");
    let work = scratch.path().join("work");
    fs::create_dir(&work).unwrap();
    repository(&valid, "a-valid", "sha1");
    commit(&valid, "valid package");
    git(&valid, &["tag", "v1"]);
    repository(&origin, "git-lib", "sha1");
    let first = commit(&origin, "initial commit");
    git(
        &origin,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{first},vendor/module"),
        ],
    );
    git(&origin, &["commit", "--quiet", "-m", "add gitlink"]);
    git(&origin, &["tag", "v1"]);
    package(
        &root,
        "app",
        "a-valid = { git = '../a-valid', tag = 'v1' }\ngit-lib = { git = '../git-lib', tag = 'v1' }",
    );
    project::update_local_lockfile(&root, &cache).unwrap();
    let lockfile = fs::read(root.join("depbolt.lock")).unwrap();

    let missing = scratch.path().join("missing-cache");
    let error =
        sources::prepare_locked_sources(&root, &missing, &work, LockedSourceAccess::Offline)
            .unwrap_err();
    assert!(error.to_string().contains("offline mode"), "{error}");
    assert!(!missing.exists());
    assert_eq!(fs::read_dir(&work).unwrap().count(), 0);

    let error = sources::prepare_locked_sources(&root, &cache, &work, LockedSourceAccess::Offline)
        .unwrap_err();
    assert!(error.to_string().contains("Git submodule"), "{error}");
    assert!(error.to_string().contains("git-lib"));
    assert_eq!(fs::read_dir(&work).unwrap().count(), 0);
    assert_eq!(fs::read(root.join("depbolt.lock")).unwrap(), lockfile);
}

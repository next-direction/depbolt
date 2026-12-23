use std::fs;
use std::os::unix::fs::{self as unix, PermissionsExt};
use std::path::Path;
use std::process::Command;

fn init(role: &str, path: &Path, success: bool) {
    let output = Command::new(env!("CARGO_BIN_EXE_depbolt-trust"))
        .args(["init", role])
        .arg(path)
        .output()
        .expect("run init");
    assert_eq!(
        output.status.success(),
        success,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn separate_roles_can_bootstrap_and_recheck_without_replacing_keys() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();

    for role in ["root", "admin", "worker"] {
        let path = dir.join(role);
        init(role, &path, true);
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o700);

        for entry in path.read_dir().unwrap() {
            let path = entry.unwrap().path();
            let original = fs::read(&path).unwrap();
            init(role, &dir.join(role), true);
            assert_eq!(original, fs::read(path).unwrap());
        }
    }

    assert!(dir.join("worker/observer.pub").is_file());

    for file in [
        "admin/targets.pub",
        "worker/snapshot.pub",
        "worker/timestamp.pub",
    ] {
        let source = dir.join(file);
        fs::copy(&source, dir.join("root").join(source.file_name().unwrap())).unwrap();
    }

    let result = Command::new(env!("CARGO_BIN_EXE_depbolt-trust"))
        .current_dir(dir)
        .args(["root", "https://example.org/team", "root", "roots.json"])
        .status()
        .unwrap();
    assert!(result.success());
    init("root", &dir.join("root"), true);
}

#[test]
fn incomplete_mismatched_and_reused_keys_are_never_repaired() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("worker");
    init("unknown", &dir, false);
    assert!(!dir.exists());
    init("worker", &dir, true);
    let public = dir.join("observer.pub");
    fs::copy(dir.join("snapshot.pub"), &public).unwrap();
    init("worker", &dir, false);
    fs::copy(dir.join("snapshot.key"), dir.join("observer.key")).unwrap();
    init("worker", &dir, false);
    fs::remove_file(&public).unwrap();
    init("worker", &dir, false);
    assert!(!public.exists());
    init("admin", &dir, false);
    assert!(!dir.join("targets.key").exists());
}

#[test]
fn rejects_empty_directories_symlinks_and_exposed_keys() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("admin");
    let link = tmp.path().join("alias");
    init("admin", &dir, true);
    unix::symlink(&dir, &link).unwrap();
    init("admin", &link.join(""), false);
    let key = dir.join("targets.key");
    fs::set_permissions(&key, fs::Permissions::from_mode(0o644)).unwrap();
    init("admin", &dir, false);
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    let public = dir.join("targets.pub");
    let moved = tmp.path().join("original.pub");
    fs::rename(&public, &moved).unwrap();
    unix::symlink(moved, public).unwrap();
    init("admin", &dir, false);
    let empty = tmp.path().join("empty");
    fs::create_dir(&empty).unwrap();
    fs::set_permissions(&empty, fs::Permissions::from_mode(0o700)).unwrap();
    init("root", &empty, false);
    assert_eq!(empty.read_dir().unwrap().count(), 0);
}

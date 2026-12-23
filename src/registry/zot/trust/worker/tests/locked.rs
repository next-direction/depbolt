use std::process::Command;

use super::*;
use crate::project::{self, LockedSourceAccess};
use crate::registry::zot::signature;

// Run the same offline API in an isolated process so parallel tests and the
// developer's real state never share an environment or a pinned root.
fn isolated() -> bool {
    let name = std::thread::current().name().unwrap().to_owned();

    if std::env::var("DEPBOLT_TEST_CHILD").as_deref() == Ok(&name) {
        return true;
    }

    let state = tempfile::tempdir().unwrap();
    let result = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &name])
        .env("DEPBOLT_TEST_CHILD", &name)
        .env("XDG_STATE_HOME", state.path())
        .output()
        .unwrap();
    let report = String::from_utf8_lossy(&result.stdout);
    assert!(
        result.status.success() && report.contains("1 passed"),
        "{report}"
    );
    false
}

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

fn zot_fixture(root: &Path) -> String {
    use sha2::{Digest, Sha256};

    let hash = |bytes: &[u8]| format!("{:x}", Sha256::digest(bytes));
    let index = crate::registry::DEFAULT_REGISTRY;
    let name = "next-direction/demo-core";
    manifest(root, "'next-direction/demo-core' = '^0.1.0'");
    let directory = root
        .join("cache/registry-v1")
        .join(hash(format!("{index}/{name}").as_bytes()));
    fs::create_dir_all(&directory).unwrap();
    let fixture: serde_json::Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/docs/examples/remote-index.json"
    )))
    .unwrap();
    let config = fixture[0]["config"].to_string();
    let archive = b"compressed test bytes";
    let config_hash = hash(config.as_bytes());
    let archive_hash = hash(archive);
    let doc = serde_json::json!({
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "artifactType": "application/vnd.depbolt.event.v1",
        "config": {
            "mediaType": "application/vnd.depbolt.event.config.v1+json",
            "digest": format!("sha256:{config_hash}"), "size": config.len()
        },
        "layers": [{
            "mediaType": "application/vnd.depbolt.source.v1.tar+gzip",
            "digest": format!("sha256:{archive_hash}"), "size": archive.len()
        }]
    });
    let signed = signature::fixture_signature(doc, index);
    let publishers = serde_json::json!([{
        "vendor": "next-direction", "key":signed["annotations"]["dev.depbolt.key"], "status":"active"
    }]);
    let approval = setup(root, index, publishers).unwrap();
    let bundle = issue(index, approval, Seen::new(), 1, root, trust::now()).unwrap();
    let state = std::path::PathBuf::from(std::env::var_os("XDG_STATE_HOME").unwrap())
        .join("depbolt/trust")
        .join(hash(index.as_bytes()));
    fs::create_dir_all(state.parent().unwrap()).unwrap();
    fs::create_dir(&state).unwrap();
    fs::write(state.join("root.json"), &bundle.approval.roots[0]).unwrap();
    fs::write(
        state.join("current.json"),
        serde_json::to_vec(&bundle).unwrap(),
    )
    .unwrap();
    let doc = signed.to_string();
    let manifest_hash = hash(doc.as_bytes());
    fs::write(directory.join(&manifest_hash), doc).unwrap();
    fs::write(directory.join(config_hash), config).unwrap();
    fs::write(directory.join(&archive_hash), archive).unwrap();
    let lock = format!(
        r#"schema-version = 7
[dependencies."{name}"]
version = "^0.1.0"
[packages."{name}"]
index = "{index}"
version = "0.1.0"
manifest-digest = "sha256:{manifest_hash}"
archive-digest = "sha256:{archive_hash}"
dependencies = {{}}
"#
    );
    fs::write(root.join("depbolt.lock"), &lock).unwrap();
    lock
}

#[test]
fn locked_zot_rechecks_archive_size_and_hash_without_contacting_registry() {
    if !isolated() {
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let lock = zot_fixture(root);
    let load = || project::locked_sources(root, &root.join("cache"), LockedSourceAccess::Offline);
    let file = load().unwrap()["next-direction/demo-core"]
        .archive()
        .unwrap();
    let bytes = fs::read(&file).unwrap();

    for (length, expected) in [
        (bytes.len() - 1, "size"),
        (bytes.len() + 1, "size"),
        (bytes.len(), "digest"),
    ] {
        fs::write(&file, vec![0; length]).unwrap();
        let error = load().unwrap_err().to_string();
        assert!(
            error.contains(&format!("archive {expected} mismatch")),
            "{error}"
        );
    }

    assert_eq!(fs::read_to_string(root.join("depbolt.lock")).unwrap(), lock);
}

#[test]
fn locked_zot_rejects_mismatched_metadata_and_unconfigured_sources_before_fetch() {
    if !isolated() {
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let lock = zot_fixture(root);
    let load = || project::locked_sources(root, &root.join("cache"), LockedSourceAccess::Offline);
    let archive = load().unwrap()["next-direction/demo-core"]
        .archive()
        .unwrap();
    let digest = archive.file_name().unwrap().to_str().unwrap();

    for (changed, expected) in [
        (
            lock.replace("schema-version = 7", "schema-version = 5"),
            "package name",
        ),
        (lock.replace(digest, "../other"), "invalid SHA-256"),
        (
            lock.replace(digest, &"a".repeat(64)),
            "locked archive digest",
        ),
        (
            lock.replace(
                crate::registry::DEFAULT_REGISTRY,
                &format!("{}/other", crate::registry::DEFAULT_REGISTRY),
            ),
            "unconfigured registry",
        ),
        (
            lock.replace("= \"0.1.0\"", "= \"0.1.1\""),
            "locked release version",
        ),
        (
            lock.replace(
                "dependencies = {}",
                "features = ['extra']\ndependencies = {}",
            ),
            "locked graph",
        ),
        (
            lock.replace("dependencies = {}", "git = '../repo'\ndependencies = {}"),
            "git",
        ),
    ] {
        fs::write(root.join("depbolt.lock"), changed).unwrap();
        let error = load().unwrap_err().to_string();
        assert!(error.contains(expected), "expected {expected}, got {error}");
    }
}

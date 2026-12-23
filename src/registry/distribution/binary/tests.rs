use std::os::unix::fs::symlink;

use super::*;

fn variant() -> Variant {
    Variant {
        registry: "https://example.org/team".into(),
        manifest_digest: format!("sha256:{}", "1".repeat(64)),
        archive_digest: format!("sha256:{}", "2".repeat(64)),
        package: "vendor/example".into(),
        version: "1.0.0".into(),
        compatibility: "a".repeat(64),
    }
}

fn install() -> TempDir {
    let dir = tempfile::tempdir().expect("private prefix");

    for name in [
        "include/example.h",
        "lib/libexample.a",
        "lib/cmake/example.cmake",
        "lib/example.pc",
    ] {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, name).unwrap();
    }

    dir
}

fn approval(builder: &Ed25519KeyPair, vendor: &str, status: &str) -> trust::Verified {
    let key = hex::encode(builder.public_key().as_ref());
    trust::builder_trust(&variant().registry, vendor, &key, status).expect("signed test policy")
}

fn resign(root: &Path, builder: &Ed25519KeyPair, bytes: &[u8]) {
    fs::write(
        root.join("binary.sig"),
        builder.sign(&message(bytes)).as_ref(),
    )
    .unwrap();
}

#[test]
fn restores_only_requested_variant_and_cmake_payload() {
    let builder = temporary_builder();
    let trust = approval(&builder, "vendor", "active");
    let package = LocalPackage::create(install().path(), &variant(), &builder).unwrap();
    let prefix = package
        .verify(&variant(), &trust)
        .unwrap()
        .expect("matching variant");

    for name in [
        "include/example.h",
        "lib/libexample.a",
        "lib/cmake/example.cmake",
    ] {
        assert_eq!(fs::read_to_string(prefix.path().join(name)).unwrap(), name);
    }

    assert!(!prefix.path().join("lib/example.pc").exists());

    for other in [
        Variant {
            manifest_digest: format!("sha256:{}", "3".repeat(64)),
            ..variant()
        },
        Variant {
            archive_digest: format!("sha256:{}", "4".repeat(64)),
            ..variant()
        },
        Variant {
            package: "other/example".into(),
            ..variant()
        },
        Variant {
            version: "1.0.1".into(),
            ..variant()
        },
        Variant {
            compatibility: "b".repeat(64),
            ..variant()
        },
    ] {
        assert!(package.verify(&other, &trust).unwrap().is_none());
    }
}

#[test]
fn corruption_is_fatal_even_for_another_variant() {
    let builder = temporary_builder();
    let trust = approval(&builder, "vendor", "active");
    let package = LocalPackage::create(install().path(), &variant(), &builder).unwrap();
    let archive = package.directory.path().join("install.tar.gz");
    let json = package.directory.path().join("binary.json");
    let mut other = variant();
    other.compatibility = "c".repeat(64);
    fs::write(archive, b"changed").unwrap();
    let err = package.verify(&other, &trust).unwrap_err();
    assert_eq!(err.to_string(), "binary archive digest mismatch");

    let mut metadata: Metadata = serde_json::from_slice(&fs::read(&json).unwrap()).unwrap();
    metadata.sha256 = digest(b"changed");
    fs::write(json, serde_json::to_vec(&metadata).unwrap()).unwrap();
    let err = package.verify(&other, &trust).unwrap_err();
    assert_eq!(err.to_string(), "invalid binary signature");
}

#[test]
fn rejects_malformed_even_with_valid_builder_signature() {
    let builder = temporary_builder();
    let trust = approval(&builder, "vendor", "active");
    let package = LocalPackage::create(install().path(), &variant(), &builder).unwrap();
    let path = package.directory.path().join("binary.json");
    let json = fs::read_to_string(&path).unwrap();

    for bad in [
        json.replace("\"schema\":2", "\"schema\":1"),
        json.replace('{', "{\"schema\":1,"),
        json.replace('{', "{\"extra\":1,"),
        json.replace("vendor/example", "example"),
        json.replace("1.0.0", "latest"),
        json.replace(&"a".repeat(64), &"A".repeat(64)),
        format!("{json}{}", " ".repeat(MAX_JSON as usize)),
    ] {
        fs::write(&path, &bad).unwrap();
        resign(package.directory.path(), &builder, bad.as_bytes());
        assert!(package.verify(&variant(), &trust).is_err());
    }
}

#[test]
fn rejects_links_and_incomplete_installations() {
    let builder = temporary_builder();
    let dir = install();
    let lib = dir.path().join("lib/libexample.a");
    fs::remove_file(&lib).unwrap();
    assert!(LocalPackage::create(dir.path(), &variant(), &builder).is_err());
    symlink("../include/example.h", lib).unwrap();
    assert!(LocalPackage::create(dir.path(), &variant(), &builder).is_err());
}

#[test]
fn rejects_unexpected_payload_even_with_matching_digests() {
    let dir = install();
    let builder = temporary_builder();
    let trust = approval(&builder, "vendor", "active");
    let package = LocalPackage::create(dir.path(), &variant(), &builder).unwrap();
    let root = package.directory.path();
    let json = root.join("binary.json");
    let mut metadata: Metadata = serde_json::from_slice(&fs::read(&json).unwrap()).unwrap();
    let path = "lib/example.pc";
    let files = BTreeMap::from([(path.to_owned(), path.len() as u64)]);
    let archive = archive::pack(dir.path(), &files, None).unwrap();
    metadata.sha256 = digest(&archive);
    let bytes = serde_json::to_vec(&metadata).unwrap();
    fs::write(root.join("install.tar.gz"), archive).unwrap();
    fs::write(json, &bytes).unwrap();
    resign(root, &builder, &bytes);
    assert!(package.verify(&variant(), &trust).is_err());
}

#[test]
fn rejects_unapproved_builder_even_when_signature_is_valid() {
    let builder = temporary_builder();
    let package = LocalPackage::create(install().path(), &variant(), &builder).unwrap();

    for trust in [
        approval(&builder, "vendor", "revoked"),
        approval(&builder, "other", "active"),
        approval(&temporary_builder(), "vendor", "active"),
        trust::builder_trust(
            "https://example.org/other",
            "vendor",
            &hex::encode(builder.public_key().as_ref()),
            "active",
        )
        .unwrap(),
    ] {
        let err = package.verify(&variant(), &trust).unwrap_err();
        assert_eq!(err.to_string(), "unauthorized binary builder");
    }
}

#[test]
fn requires_domain_separated_signature_before_opening_archive() {
    let builder = temporary_builder();
    let trust = approval(&builder, "vendor", "active");
    let package = LocalPackage::create(install().path(), &variant(), &builder).unwrap();
    let root = package.directory.path();
    let bytes = fs::read(root.join("binary.json")).unwrap();
    fs::remove_file(root.join("install.tar.gz")).unwrap();
    let mut other = variant();
    other.version = "2.0.0".into();

    for signature in [builder.sign(&bytes).as_ref(), &[0u8; 63], &[0u8; 64]] {
        fs::write(root.join("binary.sig"), signature).unwrap();
        let err = package.verify(&other, &trust).unwrap_err();
        assert_eq!(err.to_string(), "invalid binary signature");
    }
}

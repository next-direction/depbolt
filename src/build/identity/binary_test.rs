use std::process::Command;

use aws_lc_rs::signature::KeyPair;

use super::*;
use crate::manifest::Manifest;
use crate::project::PackageSource;
use crate::registry::distribution::binary::{self, LocalPackage, Variant};
use crate::registry::trust;

const ARCHIVE: &str = "0df52a9e12bf67fba981a6f72da8419d4d450c72ecf2d316b9a39e66ccb96573";
const SCRIPT: &str = "docs/examples/fmt-relocation.sh";

fn variant(source: &Path, configuration: &'static str) -> Variant {
    let manifest = Manifest::read(source).expect("curated fmt manifest");
    let profile = Profile {
        override_workspace: false,
        project_warnings: Vec::new(),
        cmake_name: configuration,
        cxxflags: Vec::new(),
        ldflags: Vec::new(),
    };
    let tools = Toolchain::detect().expect("installed GCC toolchain");
    let mut ids = Identities::new(&tools, configuration, &profile, Isolation::Bubblewrap);
    // Fixed offline fixture for the reviewed release. No network or publisher credentials.
    let package = PreparedPackage {
        linkage: crate::manifest::Linkage::Static,
        features: BTreeSet::new(),
        feature_options: BTreeMap::new(),
        source: PackageSource::Zot {
            repository: format!("{}/{}", crate::registry::DEFAULT_REGISTRY, manifest.name),
            manifest_digest:
                "sha256:3d5db224cd723efcde8e029982764371079186eaeb9b0078afaaef4b963a4da6".into(),
            archive_digest: format!("sha256:{ARCHIVE}"),
        },
        directory: source.into(),
        dependencies: vec![],
    };
    ids.package(&manifest.name, &package, &manifest.build)
        .expect("compute variant");
    let PackageSource::Zot {
        manifest_digest,
        archive_digest,
        ..
    } = package.source
    else {
        unreachable!("fixed Zot fixture")
    };

    Variant {
        registry: crate::registry::DEFAULT_REGISTRY.into(),
        manifest_digest,
        archive_digest,
        compatibility: ids
            .variants
            .remove(&manifest.name)
            .expect("supported toolchain"),
        package: manifest.name,
        version: manifest.version.to_string(),
    }
}

#[test]
#[ignore = "requires curated fmt, GCC, CMake, Ninja, CTest and Bubblewrap"]
fn fmt_binary_round_trip() {
    let work = tempfile::tempdir().expect("private build workspace");
    let root = work.path();
    assert!(
        Command::new("bash")
            .arg(SCRIPT)
            .arg("produce")
            .env("FMT_ARCHIVE_SHA256", ARCHIVE)
            .arg(root)
            .status()
            .unwrap()
            .success()
    );
    let source = root.join("source");
    let release = variant(&source, "Release");
    let builder = binary::temporary_builder();
    let key = hex::encode(builder.public_key().as_ref());
    let trust = trust::builder_trust(&release.registry, "depbolt", &key, "active")
        .expect("verified local TUF approval");
    let package = LocalPackage::create(&root.join("producer/install"), &release, &builder)
        .expect("package fmt");
    let debug = variant(&source, "Debug");
    assert!(package.verify(&debug, &trust).unwrap().is_none());
    let prefix = package
        .verify(&variant(&source, "Release"), &trust)
        .unwrap()
        .expect("matching Release");
    eprintln!(
        "Rejected Debug and verified Release {}",
        release.compatibility
    );
    assert!(
        Command::new("bash")
            .arg(SCRIPT)
            .arg("consume")
            .arg(root)
            .arg(prefix.path())
            .status()
            .unwrap()
            .success()
    );
}

//! Signed local round trips with ephemeral builder keys.
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

use aws_lc_rs::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

use super::{MAX_ARCHIVE, archive, invalid};
use crate::registry::json::Object;
use crate::registry::{self, QualifiedPackageName, trust};

const MAX_JSON: u64 = 4096;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Variant {
    pub registry: String,
    pub manifest_digest: String,
    pub archive_digest: String,
    pub package: String,
    pub version: String,
    pub compatibility: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Metadata {
    schema: u8,
    registry: String,
    builder: String,
    manifest_digest: String,
    archive_digest: String,
    package: String,
    version: String,
    compatibility: String,
    sha256: String,
}

fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn message(json: &[u8]) -> Vec<u8> {
    [b"depbolt-binary-v2\0".as_slice(), json].concat()
}

pub(crate) fn temporary_builder() -> Ed25519KeyPair {
    let bytes = Ed25519KeyPair::generate_pkcs8(&aws_lc_rs::rand::SystemRandom::new())
        .expect("generate temporary builder");
    Ed25519KeyPair::from_pkcs8(bytes.as_ref()).expect("read temporary builder")
}

impl Metadata {
    fn validate(&self) -> io::Result<QualifiedPackageName> {
        registry::registry_url(&self.registry)?;
        registry::check_digest(&self.manifest_digest)?;
        registry::check_digest(&self.archive_digest)?;
        Version::parse(&self.version).map_err(invalid)?;

        if self.schema != 2
            || !registry::valid_sha256_hex(&self.builder)
            || !registry::valid_sha256_hex(&self.compatibility)
            || !registry::valid_sha256_hex(&self.sha256)
        {
            return Err(invalid("invalid binary schema or digest"));
        }

        self.package.parse()
    }
}

fn layout(files: &BTreeMap<String, u64>) -> io::Result<()> {
    'layout: for lib in ["lib", "lib64"] {
        let cmake = format!("{lib}/cmake/");
        let mut headers = false;
        let mut exports = false;
        let mut library = false;

        for (name, size) in files {
            if name.starts_with("include/") {
                headers |= *size > 0;
            } else if name.starts_with(&cmake) {
                exports |= *size > 0 && name.ends_with(".cmake");
            } else if Path::new(name).parent() == Some(Path::new(lib)) && name.ends_with(".a") {
                library |= *size > 0;
            } else {
                continue 'layout;
            }
        }

        if headers && exports && library {
            return Ok(());
        }
    }

    Err(invalid(
        "expected headers, static library and CMake exports",
    ))
}

fn pack(root: &Path) -> io::Result<Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut total = 1024;
    super::collect(root, "include", true, &mut files, &mut total)?;

    for lib in ["lib", "lib64"] {
        let directory = root.join(lib);

        match directory.symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
            Ok(meta) if !meta.is_dir() => return Err(invalid("expected library directory")),
            Ok(_) => {}
        }

        super::collect(root, &format!("{lib}/cmake"), true, &mut files, &mut total)?;

        for entry in fs::read_dir(directory)? {
            let name = entry?
                .file_name()
                .into_string()
                .map_err(|_| invalid("expected UTF-8"))?;

            if name.ends_with(".a") {
                super::collect(
                    root,
                    &format!("{lib}/{name}"),
                    false,
                    &mut files,
                    &mut total,
                )?;
            }
        }
    }

    layout(&files)?;
    archive::pack(root, &files, None)
}

fn read(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    if !path.symlink_metadata()?.is_file() {
        return Err(invalid("expected regular binary package file"));
    }

    let mut bytes = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;

    if bytes.len() as u64 > limit {
        return Err(invalid("binary package file too large"));
    }

    Ok(bytes)
}

pub(crate) struct LocalPackage {
    directory: TempDir,
}

impl LocalPackage {
    pub(crate) fn create(
        root: &Path,
        variant: &Variant,
        builder: &Ed25519KeyPair,
    ) -> io::Result<Self> {
        if !root.symlink_metadata()?.is_dir() {
            return Err(invalid("expected installation directory"));
        }

        let bytes = pack(root)?;
        let metadata = Metadata {
            schema: 2,
            registry: variant.registry.clone(),
            builder: hex::encode(builder.public_key().as_ref()),
            manifest_digest: variant.manifest_digest.clone(),
            archive_digest: variant.archive_digest.clone(),
            package: variant.package.clone(),
            version: variant.version.clone(),
            compatibility: variant.compatibility.clone(),
            sha256: digest(&bytes),
        };
        metadata.validate()?;
        let json = serde_json::to_vec(&metadata).map_err(invalid)?;

        if json.len() as u64 > MAX_JSON || bytes.len() as u64 > MAX_ARCHIVE {
            return Err(invalid("binary package file too large"));
        }

        let directory = tempfile::tempdir()?;
        fs::write(directory.path().join("install.tar.gz"), bytes)?;
        fs::write(directory.path().join("binary.json"), &json)?;
        fs::write(
            directory.path().join("binary.sig"),
            builder.sign(&message(&json)).as_ref(),
        )?;
        Ok(Self { directory })
    }

    pub(crate) fn verify(
        &self,
        expected: &Variant,
        trust: &trust::Verified,
    ) -> io::Result<Option<TempDir>> {
        let root = self.directory.path();
        let json = read(&root.join("binary.json"), MAX_JSON)?;

        let Object(metadata): Object<Metadata> = serde_json::from_slice(&json).map_err(invalid)?;
        let name = metadata.validate()?;

        if metadata.registry != expected.registry {
            return Err(invalid("unexpected binary registry"));
        }

        trust.check_builder(&metadata.registry, name.vendor(), &metadata.builder)?;
        let signature = read(&root.join("binary.sig"), 64)?;
        let key = hex::decode(&metadata.builder).map_err(invalid)?;
        UnparsedPublicKey::new(&ED25519, key)
            .verify(&message(&json), &signature)
            .map_err(|_| invalid("invalid binary signature"))?;

        let bytes = read(&root.join("install.tar.gz"), MAX_ARCHIVE)?;

        if digest(&bytes) != metadata.sha256 {
            return Err(invalid("binary archive digest mismatch"));
        }

        let output = tempfile::tempdir()?;
        layout(&archive::unpack(&bytes, output.path())?)?;

        if metadata.package != expected.package
            || metadata.manifest_digest != expected.manifest_digest
            || metadata.archive_digest != expected.archive_digest
            || metadata.version != expected.version
            || metadata.compatibility != expected.compatibility
        {
            return Ok(None);
        }

        Ok(Some(output))
    }
}

mod tests;

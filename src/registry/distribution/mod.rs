//! Reproducible source packages and verification in private temporary directories.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use serde_json::{Value, json};
use tempfile::TempDir;

use super::event::{self, Event, Kind};
use crate::manifest::{BuildKind, MANIFEST_FILE_NAME, Manifest};

mod archive;
#[cfg(test)]
pub(crate) mod binary;

const MIB: u64 = 1024 * 1024;
pub(crate) const MAX_ARCHIVE: u64 = 64 * MIB;
const MAX_TAR: u64 = 256 * MIB;
const MAX_FILE: u64 = 64 * MIB;
const MAX_FILES: usize = 10_000;

fn invalid(message: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

struct Definition {
    release_manifest: Option<String>,
    config: Vec<u8>,
    event: Event,
    include: Vec<String>,
    build: BuildKind,
}

impl Definition {
    fn read(root: &Path) -> io::Result<Self> {
        let path = root.join(MANIFEST_FILE_NAME);
        let mut input = String::new();
        File::open(&path)?
            .take(MIB + 1)
            .read_to_string(&mut input)?;

        if input.len() as u64 > MIB {
            return Err(invalid("manifest exceeds 1 MiB"));
        }

        let manifest = Manifest::parse_at(&path, &input).map_err(invalid)?;
        let name = manifest.name.parse()?;
        let table = input.parse::<toml::Table>().map_err(invalid)?;

        for key in ["adapters", "overrides"] {
            if table.contains_key(key) {
                return Err(invalid(format!("{key} cannot be distributed")));
            }
        }

        let include = table
            .get("distribution")
            .and_then(|d| d.get("include"))
            .and_then(toml::Value::as_array)
            .ok_or_else(|| invalid("missing distribution.include"))?
            .iter()
            .map(|v| v.as_str().expect("validated include path").to_owned())
            .collect();
        let mut config = serde_json::to_value(&table["package"]).map_err(invalid)?;
        config["kind"] = json!("release");
        config["schema-version"] = json!(1);

        for key in ["dependencies", "target", "features"] {
            if let Some(value) = table.get(key) {
                config[key] = serde_json::to_value(value).map_err(invalid)?;
            }
        }

        expand(&mut config);

        if let Some(targets) = config.get_mut("target").and_then(Value::as_object_mut) {
            for target in targets.values_mut() {
                expand(target);
            }
        }

        if let Some(features) = config.get_mut("features").and_then(Value::as_object_mut) {
            for feature in features.values_mut() {
                if let Some(fields) = feature.as_object_mut() {
                    fields.remove("cmake-options");
                }
            }
        }

        let config = serde_json::to_vec(&config).map_err(invalid)?;
        let event = event::read(&name, &config)?;
        let mut table = table;
        let development = table.remove("dev-dependencies");
        let profiles = table.remove("profile");
        let release_manifest = (development.is_some() || profiles.is_some())
            .then(|| toml::to_string(&table))
            .transpose()
            .map_err(invalid)?;
        Ok(Self {
            release_manifest,
            config,
            event,
            include,
            build: manifest.build,
        })
    }

    fn files(&self, root: &Path) -> io::Result<BTreeMap<String, u64>> {
        let mut files = BTreeMap::new();
        let mut total = 1024;

        for entry in
            std::iter::once(MANIFEST_FILE_NAME).chain(self.include.iter().map(String::as_str))
        {
            let path = entry.strip_suffix('/').unwrap_or(entry);
            archive::validate_path(path)?;
            let mut parent = root.to_path_buf();

            for part in Path::new(path).parent().expect("nonempty relative path") {
                parent.push(part);

                if !parent.symlink_metadata()?.is_dir() {
                    return Err(invalid(format!("expected a regular directory: {part:?}")));
                }
            }

            collect(root, path, entry.ends_with('/'), &mut files, &mut total)?;
        }

        let Kind::Release(release) = &self.event.kind else {
            return Err(invalid("expected a release"));
        };

        if release.license.contains("LicenseRef-")
            && files.get("LICENSE").is_none_or(|size| *size == 0)
        {
            return Err(invalid("LicenseRef requires a nonempty LICENSE"));
        }

        match &self.build {
            BuildKind::Library { .. }
                if !files
                    .keys()
                    .any(|f| f.starts_with("src/") && f.ends_with(".cpp"))
                    || !files.keys().any(|f| f.starts_with("include/")) =>
            {
                return Err(invalid(
                    "library requires public files in include/ and .cpp sources in src/",
                ));
            }
            BuildKind::CmakeLibrary { .. } if !files.contains_key("CMakeLists.txt") => {
                return Err(invalid("missing CMakeLists.txt"));
            }
            BuildKind::HeaderOnly { include_dir }
                if !files.keys().any(|file| {
                    file != MANIFEST_FILE_NAME
                        && file != "LICENSE"
                        && (include_dir == "." || Path::new(file).starts_with(include_dir))
                }) =>
            {
                return Err(invalid("no files in public include directory"));
            }
            _ => {}
        }

        Ok(files)
    }
}

fn expand(scope: &mut Value) {
    if let Some(deps) = scope.get_mut("dependencies").and_then(Value::as_object_mut) {
        for dep in deps.values_mut() {
            if dep.is_string() {
                *dep = json!({"version":dep});
            }
        }
    }
}

fn collect(
    root: &Path,
    path: &str,
    directory: bool,
    files: &mut BTreeMap<String, u64>,
    total: &mut u64,
) -> io::Result<()> {
    archive::validate_path(path)?;
    let source = root.join(path);
    let meta = source
        .symlink_metadata()
        .map_err(|e| invalid(format!("{path}: {e}")))?;

    if directory && meta.is_dir() {
        let before = files.len();

        for item in fs::read_dir(source)? {
            let item = item?;
            let component = item
                .file_name()
                .into_string()
                .map_err(|_| invalid("expected UTF-8"))?;
            collect(
                root,
                &format!("{path}/{component}"),
                item.file_type()?.is_dir(),
                files,
                total,
            )?;
        }

        if before == files.len() {
            return Err(invalid(format!("empty distribution directory {path}")));
        }
    } else if !directory && meta.is_file() && meta.nlink() == 1 {
        if files.len() >= MAX_FILES || meta.len() > MAX_FILE {
            return Err(invalid("file count or size limit exceeded"));
        }

        *total += 512 + meta.len().next_multiple_of(512);

        if *total > MAX_TAR || files.insert(path.to_owned(), meta.len()).is_some() {
            return Err(invalid(format!(
                "archive too large or duplicate path: {path}"
            )));
        }
    } else {
        return Err(invalid(format!("unexpected file type: {path}")));
    }

    Ok(())
}

/// Verifies compressed bytes and the complete index entry before exposing any files.
/// Returns a fresh private directory deleted on drop. Errors discard partial output.
/// Does not run build scripts or establish the publisher's identity.
pub fn extract(bytes: &[u8], digest: &str, expected: &Event) -> io::Result<TempDir> {
    if bytes.len() as u64 > MAX_ARCHIVE || super::zot::digest(bytes) != digest {
        return Err(invalid("archive size or digest mismatch"));
    }

    let directory = tempfile::tempdir()?;
    let files = archive::unpack(bytes, directory.path())?;
    let definition = Definition::read(directory.path())?;

    if definition.release_manifest.is_some()
        || definition.event != *expected
        || definition.files(directory.path())? != files
    {
        return Err(invalid(
            "archive differs from release metadata or distribution.include",
        ));
    }

    Ok(directory)
}

pub(crate) struct Package {
    pub event: Event,
    pub config: Vec<u8>,
    pub archive: Vec<u8>,
}

pub(crate) fn prepare(root: &Path) -> io::Result<Package> {
    let definition = Definition::read(root)?;
    let mut files = definition.files(root)?;

    if let Some(text) = &definition.release_manifest {
        files.insert(MANIFEST_FILE_NAME.to_owned(), text.len() as u64);
    }

    let event = &definition.event;
    let bytes = archive::pack(root, &files, definition.release_manifest.as_deref())?;
    let digest = super::zot::digest(&bytes);
    let _verified = extract(&bytes, &digest, event)?;
    println!("{} {}", event.name, event.version);

    if let Kind::Release(release) = &event.kind {
        println!("{} ({})", release.description, release.license);

        for (name, dep) in &release.dependencies {
            println!("requires {name} {}", dep.version);
        }

        for (target, deps) in &release.target {
            for (name, dep) in deps {
                println!("{target} requires {name} {}", dep.version);
            }
        }
    }

    for (name, size) in &files {
        println!("{size:>10}  {name}");
    }

    println!(
        "{} files, {} bytes compressed, {digest}",
        files.len(),
        bytes.len()
    );

    Ok(Package {
        event: definition.event,
        config: definition.config,
        archive: bytes,
    })
}

pub(crate) fn package(root: &Path, dry_run: bool) -> io::Result<()> {
    let package = prepare(root)?;

    if !dry_run {
        let event = &package.event;
        let mut directory = root.to_owned();

        for component in [".depbolt", "packages", event.name.vendor()] {
            directory.push(component);
            crate::build::ensure_directory(&directory)?;
        }

        let path = directory.join(format!("{}-{}.tar.gz", event.name.package(), event.version));
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        file.write_all(&package.archive)?;
        file.persist(&path)?;
        println!("Created {}", path.display());
    }

    Ok(())
}

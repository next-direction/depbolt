//! Export a static snapshot for the public package directory, without fetching source archives.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write};
use std::num::NonZeroUsize;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use crate::registry::index::IndexedRelease;
use crate::registry::{self, QualifiedPackageName, ZotClient, trust};
use serde_json::{Value, json};

fn release(version: &semver::Version, item: &IndexedRelease) -> Value {
    let meta = &item.metadata;
    let mut dependencies = Vec::new();
    let common = std::iter::once((None, &meta.dependencies));
    let targets = meta
        .target
        .iter()
        .map(|(target, deps)| (Some(target), deps));

    for (target, requirements) in common.chain(targets) {
        for (name, requirement) in requirements {
            dependencies.push(json!({
                "name": name.to_string(),
                "version": requirement.version.to_string(),
                "optional": requirement.optional,
                "registry": requirement.registry.as_ref().map(url::Url::as_str),
                "target": target,
            }));
        }
    }

    json!({
        "version": version.to_string(), "description": meta.description,
        "license": meta.license, "repository": meta.repository, "homepage": meta.homepage,
        "seen": item.first_seen, "dependencies": dependencies,
        "manifest": item.manifest_digest, "archive": item.archive_digest,
    })
}

fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().expect("public directory"))?;
    tmp.write_all(bytes)?;
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o644))?;
    tmp.persist(path)?;
    Ok(())
}

fn export(dir: &Path) -> io::Result<()> {
    let client = ZotClient::new(registry::DEFAULT_REGISTRY)?
        .with_cache(dir.join("cache"))
        .with_trust()?;
    let verified = client.trusted()?;
    let public = dir.join("public");
    fs::create_dir_all(&public)?;
    let prefix = format!("{}/", client.prefix());
    let names: BTreeSet<_> = client
        .catalog()?
        .iter()
        .filter_map(|path| {
            path.strip_prefix(&prefix)?
                .parse::<QualifiedPackageName>()
                .ok()
        })
        .collect();
    let mut packages = BTreeMap::new();

    for name in names {
        let index =
            client.package_index(&name, NonZeroUsize::new(100).expect("positive page size"))?;
        let versions: Vec<_> = index
            .available()
            .rev()
            .map(|(v, item)| release(v, item))
            .collect();

        if let Some(latest) = versions.first() {
            let bytes = serde_json::to_vec(&versions)?;
            let digest = trust::digest(&bytes);
            let detail = &digest[7..];
            let path = public.join(format!("{detail}.json"));

            if !path.exists() || fs::read(&path)? != bytes {
                write(&path, &bytes)?;
            }

            packages.insert(name.to_string(), json!({
                "detail": detail, "version": latest["version"], "description": latest["description"],
                "license": latest["license"], "seen": latest["seen"],
            }));
        }
    }

    verified.fresh()?;
    let checked = trust::now();
    let expires = verified.expires.min(checked + 900);
    let snapshot =
        json!({"schema": 1, "checked": checked, "expires": expires, "packages": packages});
    write(&public.join("index.json"), &serde_json::to_vec(&snapshot)?)?;
    println!("Updated catalog with {} packages", packages.len());
    Ok(())
}

pub(super) fn run(dir: &Path, once: bool) -> io::Result<()> {
    let _guard = trust::lock(dir)?;

    loop {
        let result = export(dir);

        if once {
            return result;
        }

        let seconds = match result {
            Ok(()) => 300,
            Err(error) => {
                eprintln!("Catalog refresh failed: {error}");
                60
            }
        };
        std::thread::sleep(Duration::from_secs(seconds));
    }
}

pub(super) fn health(dir: &Path) -> io::Result<()> {
    #[derive(serde::Deserialize)]
    struct Header {
        checked: i64,
        expires: i64,
    }

    let doc: Header = serde_json::from_reader(fs::File::open(dir.join("public/index.json"))?)?;
    let now = trust::now();

    if doc.checked > now || doc.expires <= now || now.saturating_sub(doc.checked) >= 900 {
        return Err(trust::invalid("catalog refresh overdue"));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_missing_invalid_and_stale_catalogs() {
        let dir = tempfile::tempdir().unwrap();
        let public = dir.path().join("public");
        fs::create_dir(&public).unwrap();
        let index = public.join("index.json");
        assert!(health(dir.path()).is_err());
        write(&index, b"{}").unwrap();
        assert!(health(dir.path()).is_err());
        let now = trust::now();

        for (checked, expires, ok) in [
            (now, now + 900, true),
            (now - 901, now + 1, false),
            (now + 90, now + 900, false),
            (now, now, false),
        ] {
            let data = json!({"checked": checked, "expires": expires});
            write(&index, data.to_string().as_bytes()).unwrap();
            assert_eq!(health(dir.path()).is_ok(), ok);
        }
    }
}

use std::collections::BTreeSet;
use std::io;

use semver::Version;

use super::QualifiedPackageName;
use super::index::PackageIndex;

/// A package with its highest available version and that version's description.
#[derive(Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct SearchHit {
    pub name: QualifiedPackageName,
    pub version: Version,
    pub description: String,
}

/// Searches the complete catalog of a single registry by qualified name.
///
/// Pass the repository prefix without outer slashes and catalog paths relative
/// to the registry host. Matching ignores ASCII case. The loader is called once
/// per matching name and must use the same registry. No archives are needed.
///
/// Returns InvalidInput for an invalid prefix or empty query, propagates loader
/// errors and returns InvalidData for an index from a different package.
pub fn search<'a>(
    prefix: &str,
    repositories: impl IntoIterator<Item = &'a str>,
    query: &str,
    mut load: impl FnMut(&QualifiedPackageName) -> io::Result<PackageIndex>,
) -> io::Result<Vec<SearchHit>> {
    let query = query.trim().to_ascii_lowercase();

    if query.is_empty() || !super::address::valid_prefix(prefix) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a valid repository prefix and nonempty search query",
        ));
    }

    let prefix = format!("{prefix}/");
    let names: BTreeSet<_> = repositories
        .into_iter()
        .filter_map(|path| path.strip_prefix(&prefix))
        .filter(|name| name.contains(&query))
        .filter_map(|name| name.parse::<QualifiedPackageName>().ok())
        .collect();
    let mut hits = Vec::new();

    for name in names {
        let index = load(&name)?;

        if index.name() != &name {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("expected index for {name}, found {}", index.name()),
            ));
        }

        if let Some((version, release)) = index.available().next_back() {
            hits.push(SearchHit {
                name,
                version: version.clone(),
                description: release.metadata.description.clone(),
            });
        }
    }

    Ok(hits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::index::IndexEntry;
    use serde_json::Value;

    const CORE: &str = "depbolt/next-direction/demo-core";
    const COMMON: &str = "depbolt/next-direction/demo-common";

    fn load_fixture(name: &QualifiedPackageName) -> io::Result<PackageIndex> {
        let entries: Vec<Value> =
            serde_json::from_str(include_str!("../../docs/examples/remote-index.json"))
                .expect("valid registry fixture");
        read_entries(name, &entries)
    }

    fn read_entries(name: &QualifiedPackageName, entries: &[Value]) -> io::Result<PackageIndex> {
        let expected = name.to_string();
        let configs: Vec<_> = entries
            .iter()
            .filter(|item| item["config"]["name"] == expected)
            .map(|item| (item, item["config"].to_string()))
            .collect();
        PackageIndex::read(
            name,
            configs.iter().map(|(item, config)| IndexEntry {
                manifest_digest: item["manifest-digest"].as_str().expect("manifest digest"),
                archive_digest: item["archive-digest"].as_str(),
                config: config.as_bytes(),
            }),
        )
    }

    #[test]
    fn searches_names_once_and_returns_the_selected_release_description() {
        let mut calls = 0;
        let hits = search("depbolt", [CORE, COMMON, CORE], "  DEMO-  ", |name| {
            calls += 1;
            load_fixture(name)
        })
        .expect("fixture search");
        assert_eq!(calls, 2);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].name.to_string(), "next-direction/demo-common");
        assert_eq!(hits[0].version, Version::new(0, 1, 0));
        assert_eq!(hits[1].name.to_string(), "next-direction/demo-core");
        assert_eq!(hits[1].version, Version::new(0, 1, 1));
        assert_eq!(
            hits[1].description,
            "C++20 library for formatting structured records."
        );
    }

    #[test]
    fn selects_highest_available_semver_when_the_newest_release_is_yanked() {
        let mut entries: Vec<Value> =
            serde_json::from_str(include_str!("../../docs/examples/remote-index.json"))
                .expect("valid registry fixture");
        let mut older = entries[1].clone();
        older["manifest-digest"] = Value::String(format!("sha256:{}", "4".repeat(64)));
        older["config"]["version"] = Value::String("0.1.9".into());
        older["config"]["description"] = Value::String("Older release".into());
        entries.push(older);

        for item in &mut entries {
            let config = &mut item["config"];

            if config["name"] == "next-direction/demo-core" {
                config["version"] = match config["version"].as_str() {
                    Some("0.1.0") => Value::String("0.2.0".into()),
                    Some("0.1.1") => Value::String("0.1.10-rc.1".into()),
                    _ => continue,
                };
            }
        }

        let hits = search("depbolt", [CORE], "core", |name| {
            read_entries(name, &entries)
        })
        .expect("one available package");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].version.to_string(), "0.1.10-rc.1");
        assert_eq!(
            hits[0].description,
            "C++20 library for formatting structured records."
        );
    }

    #[test]
    fn filters_before_loading_and_respects_prefix_boundaries() {
        let paths = [
            "corp/cpp/next-direction/demo-core",
            "corp/cpp2/next-direction/demo-core",
            "corp/cpp/next-direction/demo-core/extra",
            "corp/cpp/Bad/demo-core",
            "corp/cpp/demo-core",
            "corp/cpp/unrelated/other",
            CORE,
        ];
        let mut calls = 0;
        let hits = search("corp/cpp", paths, "demo-core", |name| {
            calls += 1;
            load_fixture(name)
        })
        .expect("only valid names in the configured prefix");
        assert_eq!(calls, 1);
        assert_eq!(hits.len(), 1);
        let empty = search("depbolt", [CORE], "formatted", |_| {
            panic!("description search")
        })
        .expect("no name matches");
        assert!(empty.is_empty());
    }

    #[test]
    fn keeps_vendors_distinct_and_omits_packages_without_candidates() {
        let paths = ["depbolt/b/json", "depbolt/a/json", "depbolt/empty/json"];
        let hits = search("depbolt", paths, "json", |name| {
            if name.vendor() == "empty" {
                return PackageIndex::read(name, []);
            }

            let config = serde_json::json!({
                "kind":"release", "schema-version":1, "name":name.to_string(),
                "version":"1.0.0", "description":"JSON parser", "license":"MIT"
            })
            .to_string();
            PackageIndex::read(
                name,
                [IndexEntry {
                    manifest_digest: &format!("sha256:{}", name.vendor().repeat(64)),
                    archive_digest: Some(&format!("sha256:{}", "c".repeat(64))),
                    config: config.as_bytes(),
                }],
            )
        })
        .expect("vendor search");
        let names: Vec<_> = hits.iter().map(|hit| hit.name.to_string()).collect();
        assert_eq!(names, ["a/json", "b/json"]);
    }

    #[test]
    fn rejects_bad_input_and_propagates_errors_without_partial_hits() {
        for (prefix, query) in [("", "demo"), ("corp//cpp", "demo"), ("depbolt", "  ")] {
            let error = search(prefix, [CORE], query, |_| panic!("unexpected lookup"))
                .expect_err("invalid input");
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        }

        let error = search("depbolt", [CORE, COMMON], "next-direction/", |name| {
            if name.package() == "demo-core" {
                return Err(io::Error::from(io::ErrorKind::PermissionDenied));
            }

            load_fixture(name)
        })
        .expect_err("second lookup failed");
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        let error = search("depbolt", [CORE], "demo-core", |_| {
            load_fixture(&"next-direction/demo-common".parse()?)
        })
        .expect_err("mismatched index");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
}

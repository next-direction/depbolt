use std::cell::RefCell;

use serde_json::{Value, json};

use super::*;
use crate::project;
use crate::registry::index::{IndexEntry, PackageIndex};
use crate::registry::{DEFAULT_REGISTRY, IndexId, QualifiedPackageName, ReleaseSource};

const TEAM: &str = "https://example.org/team";
const CONFIG: &str = "[registries.team]\nurl = 'https://example.org/team'";
const CORE: &str = "'vendor/core' = '^1.0.0'";

fn project_at(root: &Path, deps: &str, config: &str) -> Project {
    fs::write(
        root.join("depbolt.toml"),
        format!(
            "schema-version = 1\n[package]\nname = 'app'\nversion = '0.1.0'\n\
        [build]\nkind = 'executable'\ncpp-standard = 20\n[dependencies]\n{deps}\n"
        ),
    )
    .unwrap();

    if !config.is_empty() {
        fs::create_dir_all(root.join(".depbolt")).unwrap();
        fs::write(root.join(".depbolt/config.toml"), config).unwrap();
    }

    project::find_project(root).unwrap()
}

fn release(version: &str) -> Value {
    json!({"kind":"release","version":version,"description":"Library","license":"MIT"})
}

fn index(name: &QualifiedPackageName, events: Vec<Value>) -> io::Result<PackageIndex> {
    let mut entries = Vec::new();

    for (i, mut event) in events.into_iter().enumerate() {
        event["name"] = json!(name.to_string());
        event["schema-version"] = json!(1);
        let archive = (event["kind"] == "release").then(|| format!("sha256:{:064x}", i + 100));
        entries.push((format!("sha256:{i:064x}"), archive, event.to_string()));
    }

    PackageIndex::read(
        name,
        entries.iter().map(|(digest, archive, bytes)| IndexEntry {
            manifest_digest: digest,
            archive_digest: archive.as_deref(),
            config: bytes.as_bytes(),
        }),
    )
}

#[test]
fn default_without_config_skips_yanked_and_conflicting_releases() {
    let root = tempfile::tempdir().unwrap();
    let project = project_at(root.path(), CORE, "");
    let result = project
        .resolve_registry_releases(None, &|url, name| {
            assert_eq!(url, DEFAULT_REGISTRY);
            assert_eq!(name.to_string(), "vendor/core");
            let yank = json!({
                "kind": "yank", "version": "1.1.0",
                "id": "550e8400-e29b-41d4-a716-446655440000"
            });
            let releases = vec![
                release("1.0.0"),
                release("1.1.0"),
                release("1.2.0"),
                release("1.2.0"),
                yank,
            ];
            index(name, releases)
        })
        .unwrap();
    let (id, (version, selected)) = result.first_key_value().unwrap();
    assert_eq!(id.index, IndexId::Remote(DEFAULT_REGISTRY.parse().unwrap()));
    assert_eq!(*version, Version::new(1, 0, 0));

    let ReleaseSource::Zot {
        manifest_digest,
        archive_digest,
    } = &selected.source
    else {
        panic!("expected immutable Zot references");
    };

    assert_eq!(*manifest_digest, format!("sha256:{:064x}", 0));
    assert_eq!(*archive_digest, format!("sha256:{:064x}", 100));
    assert!(!root.path().join("depbolt.lock").exists());
}

#[test]
fn fork_unifies_direct_and_transitive_edges_and_routes_its_children() {
    let root = tempfile::tempdir().unwrap();
    let deps = format!(
        "{CORE}\n'vendor/app' = '1.0.0'\n[[overrides]]\nname='vendor/core'\nregistry='team'"
    );
    let project = project_at(root.path(), &deps, CONFIG);
    let seen = RefCell::new(Vec::new());
    let result = project
        .resolve_registry_releases(None, &|url, name| {
            seen.borrow_mut().push((url.to_owned(), name.to_string()));
            let mut item = release("1.0.0");

            match (url, name.to_string().as_str()) {
                (DEFAULT_REGISTRY, "vendor/app") => {
                    item["dependencies"] =
                        json!({"vendor/core":{"version":"1.0.0","features":["extra"]}});
                }
                (TEAM, "vendor/core") => {
                    item["dependencies"] = json!({
                        "vendor/util":{"version":"1.0.0","optional":true},
                        "other/util":{"version":"1.0.0","registry":DEFAULT_REGISTRY}
                    });
                    item["features"] = json!({"extra":{"dependencies":["vendor/util"]}});
                    return index(name, vec![item, release("1.1.0")]);
                }
                (TEAM, "vendor/util") | (DEFAULT_REGISTRY, "other/util") => {}
                _ => panic!("unexpected lookup {url}/{name}"),
            }

            index(name, vec![item])
        })
        .unwrap();
    assert_eq!(seen.borrow().len(), 4);
    assert_eq!(result.len(), 4);
    assert!(result.values().all(|(v, _)| v == &Version::new(1, 0, 0)));
}

#[test]
fn filters_native_edges_and_respects_disabled_defaults() {
    let root = tempfile::tempdir().unwrap();

    for defaults in [true, false] {
        let deps = format!("'vendor/core' = {{version='1.0.0',default-features={defaults}}}");
        let project = project_at(root.path(), &deps, "");
        let result = project
            .resolve_registry_releases(None, &|_, name| {
                let mut item = release("1.0.0");

                if name.package() == "core" {
                    item["dependencies"] =
                        json!({"vendor/opt":{"version":"1.0.0","optional":true}});
                    item["features"] =
                        json!({"extras":{"default":true,"dependencies":["vendor/opt"]}});
                    item["target"] = json!({
                        "linux":{"dependencies":{"vendor/linux":{"version":"1.0.0"}}},
                        "linux-x86_64":{"dependencies":{"vendor/x86":{"version":"1.0.0"}}},
                        "linux-aarch64":{"dependencies":{"vendor/arm":{"version":"1.0.0"}}}
                    });
                }

                index(name, vec![item])
            })
            .unwrap();
        let has = |name| result.keys().any(|id| id.name == name);
        assert!(has("vendor/linux"));
        assert_eq!(has("vendor/x86"), cfg!(target_arch = "x86_64"));
        assert_eq!(has("vendor/arm"), cfg!(target_arch = "aarch64"));
        assert_eq!(has("vendor/opt"), defaults);
    }
}

#[test]
fn disallows_unknown_external_prefix_before_access_and_never_falls_back() {
    let root = tempfile::tempdir().unwrap();
    let project = project_at(root.path(), CORE, CONFIG);
    let error = project
        .resolve_registry_releases(None, &|url, name| {
            assert_eq!(url, DEFAULT_REGISTRY);
            let mut item = release("1.0.0");
            item["dependencies"] =
                json!({"vendor/util":{"version":"1.0.0","registry":"https://example.org/other"}});
            index(name, vec![item])
        })
        .unwrap_err();
    assert!(
        error.to_string().contains("unconfigured registry"),
        "{error}"
    );

    let deps = format!("{CORE}\n[[overrides]]\nname='vendor/core'\nregistry='team'");
    let project = project_at(root.path(), &deps, CONFIG);
    let result = project.resolve_registry_releases(None, &|url, name| {
        assert_eq!(url, TEAM);
        index(name, vec![release("2.0.0")])
    });
    assert!(matches!(result, Err(ResolutionError::Conflict(_))));
}

#[test]
fn backtracks_when_newest_parent_would_mix_origins_or_linkage() {
    let root = tempfile::tempdir().unwrap();

    for edge in [
        json!({"version":"1.0.0","registry":TEAM}),
        json!({"version":"1.0.0","linkage":"shared"}),
    ] {
        for allow_older in [true, false] {
            let deps = format!("{CORE}\n'vendor/app' = '^1.0.0'");
            let project = project_at(root.path(), &deps, CONFIG);
            let result = project.resolve_registry_releases(None, &|_, name| {
                let mut items = vec![release("1.0.0")];

                if name.package() == "app" {
                    let mut item = release("1.1.0");
                    item["dependencies"] = json!({"vendor/core":edge});

                    if !allow_older {
                        items.clear();
                    }

                    items.push(item);
                }

                index(name, items)
            });

            if allow_older {
                let selected = result.unwrap();
                assert_eq!(selected.len(), 2);
                assert!(selected.values().all(|(v, _)| v == &Version::new(1, 0, 0)));
            } else {
                assert!(matches!(result, Err(ResolutionError::Conflict(_))));
            }
        }
    }
}

#[test]
fn rejects_alias_loops_mixed_kinds_and_ambiguous_config_before_loading() {
    let root = tempfile::tempdir().unwrap();
    let deps = "'vendor/core' = { version='1.0.0', registry='team' }";

    for (requests, config) in [
        (deps, "[registries.team]\npath='../index'"),
        ("core = { version='1.0.0', registry='team' }", CONFIG),
        (
            deps,
            "[registries.team]\nurl='https://example.org/team'\npath='../index'",
        ),
        (deps, "[registries.team]\nurl='http://example.org/team'"),
        (
            deps,
            "[registries.team]\nurl='https://example.org:443/team'",
        ),
        (
            "'vendor/core'='1.0.0'\n[[overrides]]\nname='vendor/core'\nregistry='team'",
            &format!("[registries.team]\nurl='{DEFAULT_REGISTRY}'"),
        ),
    ] {
        let project = project_at(root.path(), requests, config);
        assert!(
            project
                .resolve_registry_releases(None, &|_, _| panic!("unexpected access"))
                .is_err()
        );
    }
}

#[test]
fn age_filter_applies_before_solving_and_exceptions_match_exactly() {
    let digest = format!("sha256:{:064x}", 0);
    let config = format!(
        r#"
[security]
minimum-release-age = "7d"
[[security.exceptions]]
registry = "{DEFAULT_REGISTRY}"
package = "vendor/core"
digest = "{digest}"
reason = "urgent patch"
"#
    );
    let root = tempfile::tempdir().unwrap();
    let project = project_at(root.path(), CORE, &config);
    let result = project
        .resolve_registry_releases(None, &|_, name| {
            index(name, vec![release("1.0.0"), release("1.1.0")])
        })
        .unwrap();
    assert_eq!(result.first_key_value().unwrap().1.0, Version::new(1, 0, 0));

    let security = parse_config(&config.parse().unwrap()).unwrap().security;
    let name = "vendor/core".parse().unwrap();
    let other = "vendor/other".parse().unwrap();
    let start = 100;
    let limit = start + 7 * 86400;
    assert!(security.check(TEAM, &name, &digest, None, limit).is_err());
    assert!(
        security
            .check(DEFAULT_REGISTRY, &other, &digest, None, limit)
            .is_err()
    );
    assert!(
        security
            .check(TEAM, &name, &digest, Some(start), limit - 1)
            .is_err()
    );
    security
        .check(TEAM, &name, &digest, Some(start), limit)
        .unwrap();

    for invalid in ["7", "0d", "-1d", "4294967296d", "7days"] {
        assert!(parse_config(&config.replace("7d", invalid).parse().unwrap()).is_err());
    }

    for invalid in ["", " "] {
        assert!(parse_config(&config.replace("urgent patch", invalid).parse().unwrap()).is_err());
    }

    assert!(parse_config(&"[security]\nminimum-release-age='7d'".parse().unwrap()).is_ok());
}

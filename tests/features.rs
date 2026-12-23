use std::fs;
use std::path::Path;

use depbolt::manifest::Manifest;
use depbolt::project::{self, LockedSourceAccess};

const LIB: &str = r#"
[dependencies]
log = { path = "../log", optional = true }

[features.logging]
dependencies = ["log"]
cmake-options = { REPORT_LOG = true }

[features.compact]
default = true
cmake-options = { WIDE_IDS = false }

[features.wide]
cmake-options = { WIDE_IDS = true }
"#;

fn package(root: &Path, name: &str, fields: &str) {
    let dir = root.join(name);
    fs::create_dir_all(&dir).unwrap();
    let kind = if name == "app" {
        "kind='executable'"
    } else {
        "kind='cmake-library'\ncmake-package='Report'\ntarget='Report::report'"
    };

    let input = format!(
        "schema-version=1\n[package]\nname='{name}'\nversion='1.0.0'\n\
        [build]\ncpp-standard=20\n{kind}\n{fields}\n"
    );
    fs::write(dir.join("depbolt.toml"), input).unwrap();
}

fn update(root: &Path) -> String {
    let path = project::update_local_lockfile(&root.join("app"), &root.join("cache")).unwrap();
    let text = fs::read_to_string(path).unwrap();
    project::locked_sources(
        &root.join("app"),
        &root.join("cache"),
        LockedSourceAccess::Offline,
    )
    .unwrap();
    text
}

#[test]
fn defaults_optional_edges_and_stale_or_conflicting_configuration() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    package(root, "report", LIB);
    let select = |options: &str| {
        package(
            root,
            "app",
            &format!("[dependencies.report]\npath='../report'\n{options}"),
        )
    };
    select("");
    let compact = update(root);
    assert!(compact.contains("WIDE_IDS = false") && !compact.contains("REPORT_LOG"));
    assert_eq!(compact, update(root));
    select("features=['wide']\ndefault-features=false");
    let wide = update(root);
    assert!(wide.contains("WIDE_IDS = true") && !wide.contains("compact"));
    assert_ne!(compact, wide);
    let app = root.join("app");
    let cache = root.join("cache");
    let lock = app.join("depbolt.lock");
    fs::write(&lock, wide.replace("WIDE_IDS = true", "WIDE_IDS = false")).unwrap();
    let err = project::locked_sources(&app, &cache, LockedSourceAccess::Offline).unwrap_err();
    assert!(err.to_string().contains("options"), "{err}");
    fs::write(&lock, &wide).unwrap();

    for (options, expected) in [
        (
            "features=['wide']",
            "compact requires WIDE_IDS=false, wide requires WIDE_IDS=true",
        ),
        ("features=['missing']", "unknown feature"),
        ("features=['logging']", "log"),
    ] {
        select(options);
        assert!(project::locked_sources(&app, &cache, LockedSourceAccess::Offline).is_err());
        let err = project::update_local_lockfile(&app, &cache).unwrap_err();
        assert!(err.to_string().contains(expected), "{err}");
        assert_eq!(fs::read_to_string(&lock).unwrap(), wide);
    }
}

#[test]
fn later_consumer_reopens_a_shared_package_and_enables_an_optional_child() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    package(
        root,
        "app",
        "[dependencies]\nfirst={path='../first'}\nsecond={path='../second'}",
    );
    package(root, "first", "[dependencies]\nreport={path='../report'}");
    package(
        root,
        "second",
        "[dependencies]\nreport={path='../report',features=['logging'],default-features=false}",
    );
    package(root, "report", LIB);
    package(root, "log", "");
    let text = update(root);
    assert!(
        text.contains("features = [\"compact\", \"logging\"]"),
        "{text}"
    );
    assert!(text.contains("[packages.log]"));
    package(
        root,
        "second",
        "[dependencies]\nreport={path='../report',default-features=false}",
    );
    let error = project::locked_sources(
        &root.join("app"),
        &root.join("cache"),
        LockedSourceAccess::Offline,
    )
    .unwrap_err();
    assert!(error.to_string().contains("second"), "{error}");
    assert!(!update(root).contains("[packages.log]"));
}

#[test]
fn rejects_malformed_features() {
    let scratch = tempfile::tempdir().unwrap();

    for invalid in [
        "[features.empty]",
        "[features.bad]\ncmake-options={CMAKE_BAD=true}",
        "[features.bad]\ndependencies=['missing']",
        "[dependencies]\nx={path='x',optional=true}",
        "[dependencies]\nx={path='x',features=['a','a']}",
        "[dependencies]\nx={path='x',default-features=0}",
        "[dependencies]\nx={path='x',optional='yes'}",
    ] {
        package(scratch.path(), "report", invalid);
        assert!(
            Manifest::read(&scratch.path().join("report")).is_err(),
            "{invalid}"
        );
    }
}

#[test]
fn registry_backtracks_on_missing_features_and_conflicts_without_leaking_edges() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let app = root.join("app");
    fs::create_dir_all(app.join(".depbolt")).unwrap();
    fs::write(
        app.join(".depbolt/config.toml"),
        "[registries.local]\npath='..'",
    )
    .unwrap();
    let release = |version: &str| {
        format!(
            "[[versions]]\nversion='{version}'\ngit='../repo'\ncommit='{}'\n",
            "a".repeat(40)
        )
    };
    let index = root.join("report.toml");
    let first = release("1.0.0");
    let second = release("1.1.0");
    let base = format!(
        "schema-version=1\nname='report'\n\
        {first}[versions.features.wide]\ncmake-options={{WIDE=true}}\n\
        [versions.features.logging]\ncmake-options={{LOG=true}}\n{second}"
    );
    package(
        root,
        "app",
        "[dependencies]\nreport={version='^1.0.0',registry='local',features=['wide','logging']}",
    );
    let project = project::find_project(&app).unwrap();

    for newer in [
        "",
        "[versions.features.wide]\ncmake-options={WIDE=true}\n\
         [versions.features.logging]\ncmake-options={WIDE=false}",
        "[versions.dependencies]\nabsent={version='1.0.0',optional=true}\n\
         [versions.features.extra]\ndependencies=['absent']",
    ] {
        fs::write(&index, format!("{base}{newer}")).unwrap();
        let versions = project.resolve_registry_versions().unwrap();
        assert_eq!(versions.len(), 1);
        assert_eq!(versions.first_key_value().unwrap().1.to_string(), "1.0.0");
    }
}

#[test]
fn standalone_library_only_activates_default_edges() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    package(root, "report", LIB);
    project::update_local_lockfile(&root.join("report"), &root.join("cache")).unwrap();
    assert!(
        project::find_project(&root.join("report"))
            .unwrap()
            .manifest
            .dependencies
            .is_empty()
    );
}

#[test]
fn registry_merges_defaults_and_transitive_optional_edges() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let app = root.join("app");
    fs::create_dir_all(app.join(".depbolt")).unwrap();
    fs::write(
        app.join(".depbolt/config.toml"),
        "[registries.local]\npath='..'",
    )
    .unwrap();
    let publish = |name: &str, fields: &str| {
        let header = format!(
            "schema-version=1\nname='{name}'\n[[versions]]\nversion='1.0.0'\ngit='../{name}'\ncommit='{}'\n",
            "a".repeat(40)
        );
        fs::write(root.join(format!("{name}.toml")), header + fields).unwrap();
    };
    publish(
        "first",
        "[versions.dependencies]\nreport={version='1.0.0',default-features=false,features=['logging']}",
    );
    publish("second", "[versions.dependencies]\nreport='1.0.0'");
    publish(
        "report",
        r#"
[versions.dependencies]
log={version="1.0.0",optional=true}
extra={version="1.0.0",optional=true}
[versions.features.logging]
dependencies=["log"]
[versions.features.standard]
default=true
dependencies=["extra"]
"#,
    );
    publish("log", "");
    let first = "[dependencies]\nfirst={version='1.0.0',registry='local'}";
    package(root, "app", first);
    let resolve = || {
        project::find_project(&app)
            .unwrap()
            .resolve_registry_versions()
            .unwrap()
            .into_keys()
            .map(|id| id.name)
            .collect::<Vec<_>>()
    };
    assert_eq!(resolve(), ["first", "log", "report"]);
    publish("extra", "");
    package(
        root,
        "app",
        &format!("{first}\nsecond={{version='1.0.0',registry='local'}}"),
    );
    assert_eq!(resolve(), ["extra", "first", "log", "report", "second"]);
}

#[test]
fn linkage_must_agree_across_active_edges_and_match_the_locked_sources() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let app = root.join("app");
    let cache = root.join("cache");
    let lock = app.join("depbolt.lock");
    let library = "linkage=['static','shared']";
    package(root, "core", library);
    let select = |mode: &str| {
        package(
            root,
            "app",
            &format!(
                "[dependencies]\ncore={{path='../core',linkage='{mode}'}}\nwrapper={{path='../wrapper'}}"
            ),
        );
    };
    let wrapper = |mode: &str| {
        package(
            root,
            "wrapper",
            &format!("[dependencies]\ncore={{path='../core',linkage='{mode}'}}"),
        );
    };
    select("shared");
    wrapper("shared");
    let shared = update(root);
    assert_eq!(shared.matches("linkage = \"shared\"").count(), 2);

    for invalid in [
        "linkage=[]",
        "linkage=['auto']",
        "linkage=['shared','shared']",
    ] {
        package(root, "core", invalid);
        assert!(Manifest::read(&root.join("core")).is_err(), "{invalid}");
    }

    package(root, "core", "");
    assert!(project::locked_sources(&app, &cache, LockedSourceAccess::Offline).is_err());
    let error = project::update_local_lockfile(&app, &cache).unwrap_err();
    assert!(
        error.to_string().contains("does not support shared"),
        "{error}"
    );
    package(root, "core", library);
    wrapper("static");
    assert!(project::locked_sources(&app, &cache, LockedSourceAccess::Offline).is_err());
    let error = project::update_local_lockfile(&app, &cache).unwrap_err();
    assert!(error.to_string().contains("conflicting linkage"), "{error}");
    assert_eq!(fs::read_to_string(lock).unwrap(), shared);
    select("static");
    assert!(project::locked_sources(&app, &cache, LockedSourceAccess::Offline).is_err());
    assert!(!update(root).contains("linkage"));
}

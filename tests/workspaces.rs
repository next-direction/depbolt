use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

const FILE: &str = "depbolt-workspace.toml";

fn invoke(root: &Path, args: &[&str], status: i32) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_depbolt"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(status), "{args:?}: {output:?}");
    String::from_utf8(if status == 0 {
        output.stdout
    } else {
        output.stderr
    })
    .unwrap()
}

#[test]
fn invalid_members_fail_before_any_updates_and_do_not_affect_single_projects() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    invoke(root, &["new", "app"], 0);
    let app = root.join("app");
    fs::create_dir(root.join("bad")).unwrap();
    fs::write(root.join("bad/depbolt.toml"), "invalid").unwrap();
    symlink("app", root.join("alias")).unwrap();
    fs::create_dir(root.join("link")).unwrap();
    symlink("../app/depbolt.toml", root.join("link/depbolt.toml")).unwrap();

    for member in [
        "app", "missing", "/tmp", "../app", "app/.", "app//src", "app/src", "bad", "alias", "link",
    ] {
        fs::write(root.join(FILE), format!("members = ['app', '{member}']")).unwrap();
        let error = invoke(root, &["update"], 1);
        assert!(
            error.contains("members[1]") && error.contains(member),
            "{error}"
        );
        assert!(!app.join("depbolt.lock").exists());
    }

    for invalid in [
        "",
        "members = []",
        "members = ['app', 1]",
        "members = ['app']\nextra = 1",
    ] {
        fs::write(root.join(FILE), invalid).unwrap();
        assert!(invoke(root, &["update"], 1).contains(FILE));
        assert!(!app.join("depbolt.lock").exists());
    }

    fs::write(root.join(FILE), "members = ['app']").unwrap();
    let error = invoke(root, &["update", "--locked"], 1);
    assert!(error.contains("depbolt.lock"), "{error}");
    assert!(!app.join("depbolt.lock").exists());
    fs::write(root.join(FILE), "members = ['missing']").unwrap();
    invoke(&app.join("src"), &["update"], 0);
    assert!(app.join("depbolt.lock").exists());
}

#[test]
fn stops_on_first_project_error_and_keeps_completed_updates() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    for name in ["first", "broken", "last"] {
        invoke(root, &["new", name], 0);
    }

    fs::write(root.join(FILE), "members = ['first', 'broken', 'last']").unwrap();
    fs::write(root.join("broken/depbolt.lock"), "invalid").unwrap();
    let error = invoke(root, &["update", "--offline"], 1);
    assert!(
        error.contains("broken:") && error.contains("depbolt.lock"),
        "{error}"
    );
    assert!(root.join("first/depbolt.lock").is_file());
    assert!(!root.join("last/depbolt.lock").exists());
    assert!(!root.join("depbolt.lock").exists());
}

#[test]
#[ignore = "requires installed GCC, CMake, and Ninja"]
fn builds_and_tests_two_independent_consumers_of_one_local_header() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("common/include")).unwrap();
    fs::write(
        root.join("common/include/shared.hpp"),
        "constexpr int answer = 42;\n",
    )
    .unwrap();
    fs::write(
        root.join("common/depbolt.toml"),
        "schema-version = 1\n[package]\nname = 'common'\nversion = '1.0.0'\n\
         [build]\nkind = 'header-only'\ninclude-dir = 'include'\ncpp-standard = 20\n",
    )
    .unwrap();
    let apps = root.join("apps");
    fs::create_dir(&apps).unwrap();
    fs::write(root.join(FILE), "members = ['apps/web', 'apps/cli']").unwrap();

    for name in ["web", "cli"] {
        invoke(&apps, &["new", name], 0);
        let app = apps.join(name);
        invoke(&app, &["add", "common", "--path", "../../common"], 0);
        fs::write(
            app.join("src/main.cpp"),
            "#include <shared.hpp>\n\nint main() {\n    return answer == 42 ? 0 : 1;\n}\n",
        )
        .unwrap();
        invoke(&app, &["update", "--offline"], 0);
        invoke(&app, &["build"], 0);
    }

    let locks =
        || ["web", "cli"].map(|name| fs::read(apps.join(name).join("depbolt.lock")).unwrap());
    let original = locks();
    invoke(root, &["update", "--offline"], 0);
    invoke(root, &["update", "--locked", "--offline"], 0);
    let build = invoke(root, &["build", "--release", "--locked", "--offline"], 0);
    assert_eq!(build.matches("Built ").count(), 2, "{build}");
    let test = invoke(root, &["test", "--offline"], 0);
    assert_eq!(test.matches("100% tests passed").count(), 2, "{test}");
    assert_eq!(locks(), original);
    assert!(!root.join("depbolt.lock").exists());
}

fn append_profile(root: &Path, definition: &str) {
    let path = root.join("depbolt.toml");
    let original = fs::read_to_string(&path).unwrap();
    fs::write(path, original + "\n" + definition).unwrap();
}

#[test]
fn profiles_are_checked_for_all_members_before_building() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    invoke(root, &["new", "one"], 0);
    invoke(root, &["new", "two"], 0);
    let first = root.join("one");
    let second = root.join("two");
    let definition = "[profile.checks]\ninherits = 'debug'\n";
    append_profile(&first, definition);
    fs::write(root.join(FILE), "members = ['one', 'two']").unwrap();

    for command in ["build", "test"] {
        let error = invoke(root, &[command, "--profile", "checks"], 1);
        assert!(
            error.contains("two") && error.contains("unknown profile"),
            "{error}"
        );
        assert!(!first.join(".depbolt").exists());
    }

    fs::write(
        root.join(FILE),
        format!("members = ['two', 'one']\n{definition}"),
    )
    .unwrap();

    for start in [root, first.as_path()] {
        let error = invoke(start, &["build"], 1);
        assert!(error.contains("defined in both"), "{error}");
        assert!(!second.join(".depbolt").exists());
    }
}

#[test]
fn only_explicit_members_of_the_closest_workspace_receive_profiles() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let apps = root.join("apps");
    fs::create_dir(&apps).unwrap();
    invoke(&apps, &["new", "one"], 0);
    let profile = "[profile.outer]\ninherits = 'release'\n";
    fs::write(
        root.join(FILE),
        format!("members = ['apps/one']\n{profile}"),
    )
    .unwrap();
    fs::write(apps.join(FILE), "members = ['one']").unwrap();
    let start = apps.join("one/src");
    let error = invoke(&start, &["build", "--profile", "outer"], 1);
    assert!(error.contains("unknown profile"), "{error}");
    fs::write(apps.join(FILE), format!("members = ['other']\n{profile}")).unwrap();
    let error = invoke(&start, &["build", "--profile", "outer"], 1);
    assert!(error.contains("unknown profile"), "{error}");
}

#[test]
#[ignore = "requires installed GCC, CMake and Ninja"]
fn workspace_and_local_profiles_work_directly_and_together() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let group = root.join("group");
    fs::create_dir(&group).unwrap();
    fs::write(group.join(FILE), "members = ['one', 'two']\n[profile.shared]\ninherits = 'debug'\ncxxflags = ['-DVALUE=42']\n").unwrap();

    for (name, value) in [("one", 1), ("two", 2)] {
        invoke(&group, &["new", name], 0);
        let app = group.join(name);
        append_profile(
            &app,
            &format!("[profile.local]\ninherits = 'release'\ncxxflags = ['-DVALUE={value}']\n"),
        );
        fs::write(
            app.join("src/main.cpp"),
            format!(
                r#"int main() {{
#ifdef NDEBUG
    return VALUE == {value} ? 0 : 1;
#else
    return VALUE == 42 ? 0 : 1;
#endif
}}
"#
            ),
        )
        .unwrap();
    }

    let one = group.join("one");
    invoke(&one.join("src"), &["run", "--profile", "shared"], 0);
    assert!(!group.join("two/.depbolt").exists());

    for name in ["shared", "local"] {
        let output = invoke(&group, &["test", "--profile", name], 0);
        assert_eq!(output.matches("100% tests passed").count(), 2);
    }

    append_profile(
        &group.join("two"),
        "[profile.shared]\noverride-workspace = true\ninherits = 'release'\ncxxflags = ['-DVALUE=2']\n",
    );
    invoke(&group, &["build", "--profile", "shared"], 0);
    invoke(&group, &["test", "--profile", "shared"], 0);

    let copy = root.join("copy");
    fs::create_dir_all(copy.join("src")).unwrap();

    for file in ["depbolt.toml", "src/main.cpp"] {
        fs::copy(one.join(file), copy.join(file)).unwrap();
    }

    invoke(&copy, &["run", "--profile", "local"], 0);
    assert!(invoke(&copy, &["build", "--profile", "shared"], 1).contains("unknown profile"));
}

#[test]
#[ignore = "requires the Linux C++ toolchain"]
fn libraries_build_test_package_and_link_without_a_consumer_project_per_library() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let core = root.join("packages/core");
    let headers = root.join("headers");

    for path in ["src", "tests", "include"] {
        fs::create_dir_all(core.join(path)).unwrap();
    }

    fs::create_dir_all(headers.join("include")).unwrap();
    fs::create_dir_all(headers.join("tests")).unwrap();
    fs::write(
        headers.join("depbolt.toml"),
        r#"schema-version = 1
[package]
name = "headers"
version = "1.0.0"
[build]
kind = "header-only"
cpp-standard = 20
include-dir = "include"
"#,
    )
    .unwrap();
    fs::write(
        headers.join("include/value.hpp"),
        "constexpr int value = 42;\n",
    )
    .unwrap();
    fs::write(
        headers.join("tests/value.cpp"),
        "#include <value.hpp>\nint main() {\n\n    return value != 42;\n}\n",
    )
    .unwrap();
    let manifest = r#"schema-version = 1
[package]
name = "demo/core"
version = "1.0.0"
license = "MIT"
description = "Core library"
[build]
kind = "library"
cpp-standard = 20
linkage = ["shared", "static"]
[distribution]
include = ["src/", "include/"]
"#;
    fs::write(core.join("depbolt.toml"), manifest).unwrap();
    fs::write(core.join("include/core.hpp"), "int answer();\n").unwrap();
    fs::write(
        core.join("src/core.cpp"),
        "#include <core.hpp>\nint answer() {\n\n    return 42;\n}\n",
    )
    .unwrap();
    fs::write(
        core.join("CMakeLists.txt"),
        "message(FATAL_ERROR \"not used\")",
    )
    .unwrap();
    let test = "#include <core.hpp>\nint main() {\n\n    return answer() != 42;\n}\n";
    assert!(invoke(&core, &["test"], 1).contains("tests/*.cpp"));
    fs::write(core.join("tests/check.cpp"), test).unwrap();
    assert!(invoke(&core, &["package"], 0).contains("src/core.cpp"));
    assert!(invoke(&core, &["run"], 1).contains("executable"));
    assert!(invoke(&core, &["install", "--prefix", "dist"], 1).contains("executable"));
    invoke(root, &["new", "client"], 0);
    let client = root.join("client");
    let app = client.join("depbolt.toml");
    fs::write(
        &app,
        fs::read_to_string(&app).unwrap() + "\n[dependencies]\n\"demo/core\" = \"^1.0.0\"\n",
    )
    .unwrap();
    fs::create_dir(client.join(".depbolt")).unwrap();
    fs::write(
        client.join(".depbolt/config.toml"),
        "[overrides.\"demo/core\"]\npath = '../packages/core'\n",
    )
    .unwrap();
    fs::write(client.join("src/main.cpp"), test).unwrap();
    fs::write(
        root.join(FILE),
        "members = ['headers', 'packages/core', 'client']",
    )
    .unwrap();
    invoke(root, &["update"], 0);
    let lock = fs::read(client.join("depbolt.lock")).unwrap();
    assert!(invoke(&client, &["build"], 1).contains("--allow-package-builds"));
    let config = tempfile::tempdir().unwrap();
    let run = |start: &Path, args: &[&str], success| {
        let output = Command::new(env!("CARGO_BIN_EXE_depbolt"))
            .env("XDG_CONFIG_HOME", config.path())
            .current_dir(start)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.success(), success, "{output:?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    run(root, &["permissions", "grant", "demo/core"], true);
    assert!(run(root, &["permissions", "list"], true).contains("demo/core"));
    run(&client, &["build"], true);
    let other = root.join("other");
    fs::create_dir_all(other.join("src")).unwrap();
    fs::create_dir_all(other.join("include")).unwrap();

    for file in ["depbolt.toml", "src/core.cpp", "include/core.hpp"] {
        fs::copy(core.join(file), other.join(file)).unwrap();
    }

    let config_file = client.join(".depbolt/config.toml");
    let original = fs::read_to_string(&config_file).unwrap();
    fs::write(
        &config_file,
        original.replace("../packages/core", "../other"),
    )
    .unwrap();
    run(&client, &["update", "--offline"], true);
    run(&client, &["build"], false);
    fs::write(&config_file, original).unwrap();
    run(&client, &["update", "--offline"], true);
    run(root, &["permissions", "revoke", "demo/core"], true);
    run(&client, &["build"], false);
    invoke(root, &["build", "--allow-package-builds"], 0);
    assert!(
        core.join(".depbolt/build/debug/library/lib/libdepbolt_demo_core.so")
            .is_file()
    );
    let report = invoke(
        root,
        &["test", "--offline", "--locked", "--allow-package-builds"],
        0,
    );
    for case in ["value.cpp", "check.cpp", "app_starts"] {
        assert!(report.contains(case), "{report}");
    }

    assert_eq!(lock, fs::read(client.join("depbolt.lock")).unwrap());
    fs::write(
        core.join("tests/broken.cpp"),
        "int main() {\n\n    return 1;\n}\n",
    )
    .unwrap();
    let failure = Command::new(env!("CARGO_BIN_EXE_depbolt"))
        .current_dir(root)
        .args(["test", "--allow-package-builds"])
        .output()
        .unwrap();
    assert_eq!(failure.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&failure.stdout);
    assert!(
        stdout.contains("broken.cpp") && !stdout.contains("==> client"),
        "{stdout}"
    );
}

fn library(root: &Path, name: &str, requirements: &str) {
    let dir = root.join(name);
    fs::create_dir_all(dir.join("include")).unwrap();
    fs::write(
        dir.join("include").join(format!("{name}.hpp")),
        "#pragma once\n",
    )
    .unwrap();
    fs::write(
        dir.join("depbolt.toml"),
        format!(
            r#"schema-version = 1
[package]
name = "demo/{name}"
version = "1.0.0"
license = "MIT"
description = "Example"
[build]
kind = "header-only"
include-dir = "include"
cpp-standard = 20
[distribution]
include = ["include/"]
{requirements}
"#
        ),
    )
    .unwrap();
}

#[test]
fn version_add_resolves_a_sibling_without_publishing_a_path() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join(FILE),
        "members=['api','core']\nprefer-local=true\n",
    )
    .unwrap();
    library(root, "core", "");
    library(root, "api", "");
    let api = root.join("api");
    invoke(&api, &["add", "demo/core", "--version", "^1.0.0"], 0);
    let text = fs::read_to_string(api.join("depbolt.toml")).unwrap();
    assert!(
        text.contains("\"demo/core\" = \"^1.0.0\"") && !text.contains("../core"),
        "{text}"
    );
    assert!(invoke(&api, &["tree"], 0).contains("demo/core (path ../core)"));
    let lock = fs::read(api.join("depbolt.lock")).unwrap();
    invoke(
        &api,
        &["add", "demo/other", "--version", "^1.0.0", "--offline"],
        1,
    );
    assert_eq!(lock, fs::read(api.join("depbolt.lock")).unwrap());
    assert_eq!(text, fs::read_to_string(api.join("depbolt.toml")).unwrap());
}

#[test]
fn local_members_obey_ranges_and_exclude_nested_dev_edges() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let ws = "members=['api','core','helper','runner']\nprefer-local=true\n";
    fs::write(root.join(FILE), ws).unwrap();
    library(root, "helper", "");
    library(root, "runner", "");
    library(
        root,
        "core",
        "[dependencies]\n'demo/helper'='^1.0.0'\n[dev-dependencies]\n'demo/runner'='1.0.0'",
    );
    library(root, "api", "[dependencies]\n'demo/core'='^1.0.0'");
    invoke(root, &["update", "--offline"], 0);
    let api = root.join("api");
    let lock = api.join("depbolt.lock");
    let original = fs::read_to_string(&lock).unwrap();
    assert!(original.contains("../helper") && !original.contains("runner"));
    assert!(
        fs::read_to_string(root.join("core/depbolt.lock"))
            .unwrap()
            .contains("../runner")
    );
    assert!(
        invoke(&root.join("core"), &["tree"], 0).contains("demo/runner (path ../runner) [dev]")
    );
    invoke(&api, &["fetch", "--offline"], 0);
    fs::write(root.join(FILE), ws.replace("true", "false")).unwrap();
    assert!(invoke(&api, &["fetch", "--offline"], 1).contains("run update"));
    fs::write(root.join(FILE), ws).unwrap();
    library(root, "core", "[dependencies]\n'demo/helper'='^2.0.0'");
    for args in [["update", "--offline"], ["fetch", "--offline"]] {
        assert!(invoke(&api, &args, 1).contains("does not match version"));
    }
    assert_eq!(original, fs::read_to_string(lock).unwrap());
    library(root, "core", "[dependencies]\n'demo/api'='1.0.0'");
    assert!(invoke(&api, &["update", "--offline"], 1).contains("reserved root"));
    library(
        root,
        "core",
        "[dependencies]\n'demo/helper'='1.0.0'\n[dev-dependencies]\n'demo/helper'='1.0.0'",
    );
    assert!(invoke(root, &["update"], 1).contains("already a normal dependency"));
    fs::copy(api.join("depbolt.toml"), root.join("core/depbolt.toml")).unwrap();
    assert!(invoke(root, &["update"], 1).contains("duplicate workspace package"));
}

#[test]
#[ignore = "requires the Linux C++ toolchain"]
fn test_dependencies_are_absent_from_build_and_archive() {
    use std::io::Read;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join(FILE),
        "members=['api','runner']\nprefer-local=true",
    )
    .unwrap();
    library(
        root,
        "api",
        "[dev-dependencies]\n'demo/runner'='1.0.0'\n[profile.check]\ninherits='debug'\ncxxflags=['-Wall']",
    );
    library(root, "runner", "");
    let api = root.join("api");
    fs::create_dir(api.join("src")).unwrap();
    fs::create_dir(api.join("tests")).unwrap();
    let manifest = api.join("depbolt.toml");
    let contents = fs::read_to_string(&manifest)
        .unwrap()
        .replace("header-only", "library")
        .replace("include-dir = \"include\"", "")
        .replace("[\"include/\"]", "[\"include/\",\"src/\"]");
    fs::write(&manifest, contents).unwrap();
    fs::write(api.join("src/api.cpp"),"#if __has_include(<runner.hpp>)\n#error test header leaked\n#endif\nint answer() {\n\n    return 42;\n}\n").unwrap();
    fs::write(
        api.join("tests/check.cpp"),
        "#include <runner.hpp>\nint answer();\nint main() {\n\n    return answer() != 42;\n}\n",
    )
    .unwrap();
    invoke(&api, &["update", "--offline"], 0);
    invoke(&api, &["test"], 0);
    fs::rename(root.join("runner/include"), root.join("runner/hidden")).unwrap();
    invoke(&api, &["build"], 0);
    invoke(&api, &["test"], 1);
    invoke(&api, &["package"], 0);
    let bytes = fs::read(api.join(".depbolt/packages/demo/api-1.0.0.tar.gz")).unwrap();
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(bytes.as_slice()));
    let mut text = String::new();
    archive
        .entries()
        .unwrap()
        .map(Result::unwrap)
        .find(|entry| entry.path().unwrap() == Path::new("depbolt.toml"))
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    assert!(!text.contains("profile") && !text.contains("-Wall"));
    assert!(!text.contains("dev-dependencies") && !text.contains("runner"));
}

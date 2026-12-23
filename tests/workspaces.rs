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

    let copy = root.join("copy");
    fs::create_dir_all(copy.join("src")).unwrap();

    for file in ["depbolt.toml", "src/main.cpp"] {
        fs::copy(one.join(file), copy.join(file)).unwrap();
    }

    invoke(&copy, &["run", "--profile", "local"], 0);
    assert!(invoke(&copy, &["build", "--profile", "shared"], 1).contains("unknown profile"));
}

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const DEPBOLT: &str = env!("CARGO_BIN_EXE_depbolt");

fn command(root: &Path) -> Command {
    let mut command = Command::new(DEPBOLT);
    command.current_dir(root);
    command
}

fn create_project(root: &Path) {
    let output = command(root).args(["init", "hello-cpp"]).output().unwrap();
    assert!(output.status.success(), "{output:?}");
}

fn build(root: &Path) -> Output {
    command(root).arg("build").output().unwrap()
}

#[test]
fn rejects_unsupported_projects_and_invalid_lockfiles_before_building() {
    for (change, expected) in [
        (
            "\n[dependencies]\nexample = { path = '../example' }\n",
            "depbolt.lock is missing; run update",
        ),
        ("", "depbolt.lock"),
    ] {
        let root = tempfile::tempdir().unwrap();
        create_project(root.path());
        let manifest = root.path().join("depbolt.toml");

        if change.is_empty() {
            fs::write(root.path().join("depbolt.lock"), "invalid").unwrap();
        } else {
            let original = fs::read_to_string(&manifest).unwrap();
            fs::write(&manifest, original + change).unwrap();
        }

        let output = build(root.path());
        assert_eq!(output.status.code(), Some(1));
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(expected),
            "{output:?}"
        );
        assert!(!root.path().join(".depbolt").exists());
    }

    let root = tempfile::tempdir().unwrap();
    create_project(root.path());
    let manifest = root.path().join("depbolt.toml");
    let original = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        original.replace(
            "kind = \"executable\"",
            "kind = \"header-only\"\ninclude-dir = \"include\"",
        ),
    )
    .unwrap();
    let output = build(root.path());
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("expected an include directory"));
    assert!(!root.path().join(".depbolt").exists());
}

#[test]
fn rejects_extra_build_arguments() {
    let root = tempfile::tempdir().unwrap();
    let output = command(root.path())
        .args(["build", "extra"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
}

#[test]
#[ignore = "requires installed GCC, CMake, and Ninja"]
fn builds_without_a_native_cmake_file_and_rebuilds_changed_sources() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path().join("project with spaces");
    fs::create_dir(&root).unwrap();
    create_project(&root);
    fs::remove_file(root.join("CMakeLists.txt")).unwrap();
    let manifest = root.join("depbolt.toml");
    let content = fs::read_to_string(&manifest).unwrap().replace(
        "kind = \"executable\"",
        "kind = \"executable\"\ntarget = \"greeting\"",
    );
    fs::write(&manifest, &content).unwrap();

    let output = build(&root.join("src"));
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("without isolation"));
    let executable = root.join(".depbolt/build/debug/work/bin/greeting");
    assert!(String::from_utf8_lossy(&output.stdout).contains(executable.to_str().unwrap()));
    let run = Command::new(&executable).output().unwrap();
    assert!(run.status.success());
    assert_eq!(run.stdout, b"Hello, C++!\n");
    assert!(!root.join("CMakeLists.txt").exists());
    assert!(!root.join("CMakeCache.txt").exists());
    assert_eq!(fs::read_to_string(&manifest).unwrap(), content);
    assert!(!root.join("depbolt.lock").exists());

    let native = "message(FATAL_ERROR \"native CMake file must be preserved\")\n";
    fs::write(root.join("CMakeLists.txt"), native).unwrap();
    fs::create_dir(root.join("src/detail")).unwrap();
    fs::create_dir(root.join("include")).unwrap();
    fs::write(
        root.join("include/greeting.hpp"),
        "const char* greeting();\n",
    )
    .unwrap();
    fs::write(
        root.join("src/detail/greeting.cpp"),
        "#include <greeting.hpp>\n\nconst char* greeting() {\n    return \"Updated\";\n}\n",
    )
    .unwrap();
    fs::write(root.join("src/main.cpp"), "#include <iostream>\n#include <greeting.hpp>\n\nint main() {\n    std::cout << greeting() << '\\n';\n}\n").unwrap();
    let output = build(&root);
    assert!(output.status.success(), "{output:?}");
    let run = Command::new(&executable).output().unwrap();
    assert!(run.status.success());
    assert_eq!(run.stdout, b"Updated\n");
    assert_eq!(
        fs::read_to_string(root.join("CMakeLists.txt")).unwrap(),
        native
    );

    fs::write(
        root.join("src/main.cpp"),
        "int main() {\n    broken_code();\n}\n",
    )
    .unwrap();
    let output = build(&root);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("broken_code")
            || String::from_utf8_lossy(&output.stderr).contains("broken_code")
    );
    assert_eq!(
        fs::read_to_string(root.join("CMakeLists.txt")).unwrap(),
        native
    );

    let output = command(&root).arg("clean").output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(!root.join(".depbolt/build").exists());
    assert!(!executable.exists());
    fs::write(
        root.join("src/main.cpp"),
        "int main() {\n    return 0;\n}\n",
    )
    .unwrap();
    let output = build(&root);
    assert!(output.status.success(), "{output:?}");
    assert!(executable.is_file());
}

#[test]
#[ignore = "requires installed GCC, CMake, and Ninja"]
fn protects_unowned_build_directories() {
    let root = tempfile::tempdir().unwrap();
    create_project(root.path());
    let managed = root.path().join(".depbolt");
    fs::create_dir(&managed).unwrap();
    let foreign = managed.join("foreign.txt");
    fs::write(&foreign, "keep me").unwrap();
    let output = build(root.path());
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("not a depbolt-owned build directory")
    );
    assert_eq!(fs::read_to_string(foreign).unwrap(), "keep me");
    assert!(!managed.join("build").exists());
}

fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(root)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgSign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

#[test]
#[ignore = "requires installed GCC, CMake, and Ninja"]
fn builds_locked_transitive_headers_offline_and_live_path_headers() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path().join("app");
    let local = workspace.path().join("local lib");
    let origin = workspace.path().join("git-lib");
    let cache = workspace.path().join("cache");
    fs::create_dir(&root).unwrap();
    create_project(&root);
    fs::create_dir_all(origin.join("include")).unwrap();
    fs::write(
        origin.join("depbolt.toml"),
        r#"schema-version = 1
[package]
name = "git-lib"
version = "0.1.0"
[build]
kind = "header-only"
cpp-standard = 20
include-dir = "include"
"#,
    )
    .unwrap();
    let git_header = origin.join("include/value.hpp");
    fs::write(&git_header, "#pragma once\n#define VALUE 10\n").unwrap();
    git(&origin, &["init", "--quiet", "-b", "main", "--template="]);
    git(&origin, &["add", "--all"]);
    git(&origin, &["commit", "--quiet", "-m", "first"]);
    git(&origin, &["tag", "v1"]);
    let selected = Command::new("git")
        .current_dir(&origin)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert!(selected.status.success());
    let selected = String::from_utf8(selected.stdout).unwrap();

    fs::create_dir_all(local.join("headers/api")).unwrap();
    let local_manifest = local.join("depbolt.toml");
    let manifest = format!(
        r#"schema-version = 1
[package]
name = "local-lib"
version = "0.1.0"
[build]
kind = "header-only"
cpp-standard = 20
include-dir = "headers"
[dependencies]
git-lib = {{ git = "../git-lib", commit = "{}" }}
"#,
        selected.trim()
    );
    fs::write(&local_manifest, &manifest).unwrap();
    let local_header = local.join("headers/api/result.hpp");
    fs::write(
        &local_header,
        "#pragma once\n#include <value.hpp>\n\ninline int result() {\n    return VALUE + 1;\n}\n",
    )
    .unwrap();
    // The dependency's native build must never be executed for a header-only package.
    fs::write(
        local.join("CMakeLists.txt"),
        "message(FATAL_ERROR \"unexpected package build\")\n",
    )
    .unwrap();
    let project_manifest = root.join("depbolt.toml");
    let original = fs::read_to_string(&project_manifest).unwrap();
    fs::write(
        &project_manifest,
        original + "\n[dependencies]\nlocal-lib = { path = '../local lib' }\n",
    )
    .unwrap();
    fs::write(root.join("src/main.cpp"), "#include <iostream>\n#include <api/result.hpp>\n\nint main() {\n    std::cout << result() << '\\n';\n}\n").unwrap();

    let invoke = |arg: &str, cache: &Path| {
        command(&root)
            .env("XDG_CACHE_HOME", cache)
            .arg(arg)
            .output()
            .unwrap()
    };

    let output = invoke("update", &cache);
    assert!(output.status.success(), "{output:?}");
    let lockfile = fs::read(root.join("depbolt.lock")).unwrap();

    let second = workspace.path().join("second-app");
    fs::create_dir(&second).unwrap();
    create_project(&second);
    let second_manifest = second.join("depbolt.toml");
    let original = fs::read_to_string(&second_manifest).unwrap();
    fs::write(
        &second_manifest,
        original + "\n[dependencies]\ngit-lib = { git = '../git-lib', tag = 'v1' }\n",
    )
    .unwrap();
    fs::write(second.join("src/main.cpp"), "#include <iostream>\n#include <value.hpp>\n\nint main() {\n    std::cout << VALUE << '\\n';\n}\n").unwrap();
    let output = command(&second)
        .env("XDG_CACHE_HOME", &cache)
        .arg("update")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let second_lockfile = fs::read(second.join("depbolt.lock")).unwrap();

    fs::write(&git_header, "#pragma once\n#define VALUE 99\n").unwrap();
    git(&origin, &["add", "--all"]);
    git(&origin, &["commit", "--quiet", "-m", "second"]);
    git(&origin, &["tag", "-f", "v1"]);
    fs::rename(&origin, workspace.path().join("moved-origin")).unwrap();

    let output = invoke("build", &workspace.path().join("empty-cache"));
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("offline mode"),
        "{output:?}"
    );
    assert!(
        !root
            .join(".depbolt/build/debug/configure/CMakeLists.txt")
            .exists()
    );

    let output = command(&second)
        .env("XDG_CACHE_HOME", &cache)
        .args(["build", "--locked", "--offline"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let run = Command::new(second.join(".depbolt/build/debug/work/bin/app"))
        .output()
        .unwrap();
    assert!(run.status.success(), "{run:?}");
    assert_eq!(run.stdout, b"10\n");
    assert_eq!(
        fs::read(second.join("depbolt.lock")).unwrap(),
        second_lockfile
    );

    let executable = root.join(".depbolt/build/debug/work/bin/app");

    for (offset, expected) in [(1, b"11\n"), (2, b"12\n")] {
        fs::write(&local_header, format!("#pragma once\n#include <value.hpp>\n\ninline int result() {{\n    return VALUE + {offset};\n}}\n")).unwrap();
        let output = invoke("build", &cache);
        assert!(output.status.success(), "{output:?}");
        let run = Command::new(&executable).output().unwrap();
        assert!(run.status.success(), "{run:?}");
        assert_eq!(&run.stdout, expected);
        assert_eq!(fs::read(root.join("depbolt.lock")).unwrap(), lockfile);
        assert_eq!(
            fs::read_dir(root.join(".depbolt/build/debug/sources"))
                .unwrap()
                .count(),
            0
        );
    }

    fs::write(&local_manifest, manifest.replace("headers", "missing")).unwrap();
    let output = invoke("build", &cache);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("expected an include directory"),
        "{output:?}"
    );

    fs::write(&local_manifest, manifest.replace("kind = \"header-only\"", "kind = \"cmake-library\"\ncmake-package = \"LocalLib\"\ntarget = \"LocalLib::LocalLib\"").replace("include-dir = \"headers\"\n", "")).unwrap();
    let output = invoke("build", &cache);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("CMake package builds require --allow-package-builds"),
        "{output:?}"
    );
    assert_eq!(fs::read(root.join("depbolt.lock")).unwrap(), lockfile);
    assert_eq!(
        fs::read_dir(root.join(".depbolt/build/debug/sources"))
            .unwrap()
            .count(),
        0
    );
}

fn static_library(
    directory: &Path,
    name: &str,
    cmake_package: &str,
    dependencies: &str,
    cmake_dependencies: &str,
    implementation: &str,
) {
    fs::create_dir_all(directory.join("include")).unwrap();
    fs::write(
        directory.join("depbolt.toml"),
        format!(
            r#"schema-version = 1
[package]
name = "{name}"
version = "0.1.0"
[build]
kind = "cmake-library"
cpp-standard = 20
cmake-package = "{cmake_package}"
target = "{cmake_package}::{name}"
[dependencies]
{dependencies}
"#
        ),
    )
    .unwrap();
    fs::write(
        directory.join("CMakeLists.txt"),
        format!(
            r#"cmake_minimum_required(VERSION 3.20)
project({name} LANGUAGES CXX)
message(STATUS "PACKAGE_SCRIPT_RAN: {name}")
add_library({name} STATIC library.cpp)
target_include_directories({name} PUBLIC
    $<BUILD_INTERFACE:${{CMAKE_CURRENT_SOURCE_DIR}}/include>
    $<INSTALL_INTERFACE:include>)
{cmake_dependencies}
install(TARGETS {name} EXPORT libraryTargets ARCHIVE DESTINATION lib)
install(DIRECTORY include/ DESTINATION include)
install(EXPORT libraryTargets
    FILE {cmake_package}Config.cmake
    NAMESPACE {cmake_package}::
    DESTINATION lib/cmake/{cmake_package})
"#
        ),
    )
    .unwrap();
    fs::write(directory.join("library.cpp"), implementation).unwrap();
}

#[test]
#[ignore = "requires installed GCC, CMake, and Ninja"]
fn builds_static_libraries_in_dependency_order_and_requires_permission() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path().join("app");
    let core = workspace.path().join("z-core");
    let wrapper = workspace.path().join("a-wrapper");
    let headers = workspace.path().join("headers");
    let cache = workspace.path().join("cache");
    fs::create_dir(&root).unwrap();
    create_project(&root);

    static_library(
        &core,
        "z-core",
        "Core",
        "",
        "",
        "#include <core.hpp>\n\nint core() {\n    return 40;\n}\n",
    );
    fs::write(core.join("include/core.hpp"), "int core();\n").unwrap();
    git(&core, &["init", "--quiet", "-b", "main", "--template="]);
    git(&core, &["add", "--all"]);
    git(&core, &["commit", "--quiet", "-m", "core"]);
    let selected = Command::new("git")
        .current_dir(&core)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert!(selected.status.success());
    let selected = String::from_utf8(selected.stdout).unwrap();

    fs::create_dir_all(headers.join("include")).unwrap();
    fs::write(
        headers.join("depbolt.toml"),
        r#"schema-version = 1
[package]
name = "headers"
version = "0.1.0"
[build]
kind = "header-only"
cpp-standard = 20
include-dir = "include"
"#,
    )
    .unwrap();
    fs::write(headers.join("include/factor.hpp"), "#define FACTOR 2\n").unwrap();

    let implementation = "#include <wrapper.hpp>\n#include <core.hpp>\n#include <factor.hpp>\n\nint wrapped() {\n    return core() + FACTOR;\n}\n";
    static_library(
        &wrapper,
        "a-wrapper",
        "Wrapper",
        &format!(
            "z-core = {{ git = '../z-core', commit = '{}' }}\nheaders = {{ path = '../headers' }}",
            selected.trim()
        ),
        "find_package(Core CONFIG REQUIRED)\ntarget_link_libraries(a-wrapper PRIVATE Core::z-core)",
        implementation,
    );
    fs::write(wrapper.join("include/wrapper.hpp"), "int wrapped();\n").unwrap();
    let project_manifest = root.join("depbolt.toml");
    let original = fs::read_to_string(&project_manifest).unwrap();
    fs::write(
        &project_manifest,
        original + "\n[dependencies]\na-wrapper = { path = '../a-wrapper' }\n",
    )
    .unwrap();
    fs::write(root.join("src/main.cpp"), "#include <iostream>\n#include <wrapper.hpp>\n\nint main() {\n    std::cout << wrapped() << '\\n';\n}\n").unwrap();

    let invoke = |args: &[&str]| {
        command(&root)
            // Cargo adds its own shared-library paths to the test process.
            .env_remove("LD_LIBRARY_PATH")
            .env("XDG_CACHE_HOME", &cache)
            .args(args)
            .output()
            .unwrap()
    };

    let output = invoke(&["update"]);
    assert!(output.status.success(), "{output:?}");
    let lockfile = fs::read(root.join("depbolt.lock")).unwrap();
    fs::rename(&core, workspace.path().join("removed-origin")).unwrap();

    let output = invoke(&["build"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("--allow-package-builds"),
        "{output:?}"
    );
    assert!(!String::from_utf8_lossy(&output.stdout).contains("PACKAGE_SCRIPT_RAN"));
    assert!(
        !root
            .join(".depbolt/build/debug/configure/CMakeLists.txt")
            .exists()
    );
    let executable = root.join(".depbolt/build/debug/work/bin/app");

    for (offset, expected) in [(0, b"42\n"), (1, b"43\n")] {
        fs::write(
            wrapper.join("library.cpp"),
            implementation.replace("core() + FACTOR", &format!("core() + FACTOR + {offset}")),
        )
        .unwrap();
        let output = invoke(&["build", "--allow-package-builds"]);
        assert!(output.status.success(), "{output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let wrapper_build = stdout.find("PACKAGE_SCRIPT_RAN: a-wrapper").unwrap();

        if offset == 0 {
            let core_build = stdout.find("PACKAGE_SCRIPT_RAN: z-core").unwrap();
            assert!(core_build < wrapper_build);
        } else {
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("Cache hit z-core"),
                "{output:?}"
            );
            assert!(!stdout.contains("PACKAGE_SCRIPT_RAN: z-core"));
        }
        let run = Command::new(&executable)
            .current_dir(workspace.path())
            .output()
            .unwrap();
        assert!(run.status.success(), "{run:?}");
        assert_eq!(&run.stdout, expected);
        assert_eq!(fs::read(root.join("depbolt.lock")).unwrap(), lockfile);
        assert!(
            !fs::read_dir(root.join(".depbolt/build/debug"))
                .unwrap()
                .any(|entry| {
                    entry
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .starts_with("libraries-")
                })
        );
    }

    let output = invoke(&["build"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("--allow-package-builds"),
        "{output:?}"
    );
    assert!(!String::from_utf8_lossy(&output.stdout).contains("PACKAGE_SCRIPT_RAN"));

    let manifest = wrapper.join("depbolt.toml");
    let original = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        original.replace("Wrapper::a-wrapper", "Wrapper::missing"),
    )
    .unwrap();
    let output = invoke(&["build", "--allow-package-builds"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("must export target Wrapper::missing"),
        "{output:?}"
    );
    assert_eq!(fs::read(root.join("depbolt.lock")).unwrap(), lockfile);
    assert!(
        !fs::read_dir(root.join(".depbolt/build/debug"))
            .unwrap()
            .any(|entry| {
                entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("libraries-")
            })
    );

    fs::write(&manifest, original).unwrap();
    let cmake_file = wrapper.join("CMakeLists.txt");
    let cmake = fs::read_to_string(&cmake_file).unwrap();
    fs::write(cmake_file, cmake.replace(" STATIC ", " SHARED ")).unwrap();
    fs::write(
        wrapper.join("library.cpp"),
        "#include <wrapper.hpp>\n\nint wrapped() {\n    return 7;\n}\n",
    )
    .unwrap();
    let output = invoke(&["build", "--allow-package-builds"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("must be an imported static library"),
        "{output:?}"
    );
    assert_eq!(fs::read(root.join("depbolt.lock")).unwrap(), lockfile);
}

#[test]
#[ignore = "requires installed GCC, CMake, and Ninja"]
fn builds_external_packages_with_explicit_adapters() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path().join("app");
    let headers = workspace.path().join("headers");
    let library = workspace.path().join("external");
    let cache = workspace.path().join("cache");
    fs::create_dir(&root).unwrap();
    create_project(&root);
    fs::create_dir_all(headers.join("single_include")).unwrap();
    fs::write(
        headers.join("single_include/factor.hpp"),
        "#define FACTOR 2\n",
    )
    .unwrap();
    static_library(
        &library,
        "external",
        "External",
        "",
        r#"option(EXTERNAL_EXTRA "Extra value" OFF)
if(EXTERNAL_EXTRA)
    target_compile_definitions(external PRIVATE EXTRA=40)
else()
    target_compile_definitions(external PRIVATE EXTRA=10)
endif()
"#,
        "#include <external.hpp>\n\nint external() {\n    return EXTRA;\n}\n",
    );
    fs::write(library.join("include/external.hpp"), "int external();\n").unwrap();
    fs::remove_file(library.join("depbolt.toml")).unwrap();
    git(&library, &["init", "--quiet", "-b", "main", "--template="]);
    git(&library, &["add", "--all"]);
    git(&library, &["commit", "--quiet", "-m", "external library"]);
    git(&library, &["tag", "v1"]);
    fs::write(root.join("src/main.cpp"), "#include <iostream>\n#include <external.hpp>\n#include <factor.hpp>\n\nint main() {\n    std::cout << external() + FACTOR << '\\n';\n}\n").unwrap();

    let manifest = root.join("depbolt.toml");
    let base = fs::read_to_string(&manifest).unwrap()
        + "\n[dependencies]\nexternal = { git = '../external', tag = 'v1' }\nheaders = { path = '../headers' }\n";
    let adapters = r#"
[adapters.headers]
kind = "header-only"
cpp-standard = 20
include-dir = "single_include"

[adapters.external]
kind = "cmake-library"
cpp-standard = 20
cmake-package = "External"
target = "External::external"

[adapters.external.cmake-options]
EXTERNAL_EXTRA = true
"#;
    let invoke = |args: &[&str]| {
        command(&root)
            .env("XDG_CACHE_HOME", &cache)
            .args(args)
            .output()
            .unwrap()
    };

    fs::write(&manifest, &base).unwrap();
    let output = invoke(&["update"]);
    assert!(output.status.success(), "{output:?}");
    let lockfile = fs::read(root.join("depbolt.lock")).unwrap();
    fs::rename(&library, workspace.path().join("moved-origin")).unwrap();

    let output = invoke(&["build", "--allow-package-builds"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("provide an explicit adapter"));

    let adapted = base.clone() + adapters;
    fs::write(&manifest, &adapted).unwrap();
    for args in [
        &["run"][..],
        &["run", "--", "--allow-package-builds"][..],
        &["test"][..],
    ] {
        let output = invoke(args);
        assert_eq!(output.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&output.stderr).contains("--allow-package-builds"));
        assert!(!String::from_utf8_lossy(&output.stdout).contains("PACKAGE_SCRIPT_RAN"));
    }

    for (enabled, expected) in [(true, b"42\n"), (false, b"12\n")] {
        fs::write(
            &manifest,
            adapted.replace(
                "EXTERNAL_EXTRA = true",
                &format!("EXTERNAL_EXTRA = {enabled}"),
            ),
        )
        .unwrap();
        let output = invoke(&["build", "--allow-package-builds"]);
        assert!(output.status.success(), "{output:?}");
        let run = Command::new(root.join(".depbolt/build/debug/work/bin/app"))
            .current_dir(workspace.path())
            .output()
            .unwrap();
        assert!(run.status.success(), "{run:?}");
        assert_eq!(&run.stdout, expected);
        assert_eq!(fs::read(root.join("depbolt.lock")).unwrap(), lockfile);
    }

    let output = invoke(&["run", "--allow-package-builds"]);
    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.ends_with(b"12\n"), "{output:?}");
    assert_eq!(fs::read(root.join("depbolt.lock")).unwrap(), lockfile);

    let output = invoke(&["test", "--allow-package-builds"]);
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("app_starts"));
    assert_eq!(fs::read(root.join("depbolt.lock")).unwrap(), lockfile);

    let prefix = workspace.path().join("install prefix");
    let output = invoke(&["install", "--prefix", "../install prefix"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(!prefix.exists());

    let output = invoke(&[
        "install",
        "--release",
        "--prefix",
        "../install prefix",
        "--allow-package-builds",
    ]);
    assert!(output.status.success(), "{output:?}");
    let installed = prefix.join("bin/app");
    assert!(installed.is_file());
    let output = invoke(&["clean"]);
    assert!(output.status.success(), "{output:?}");
    let run = Command::new(&installed)
        .current_dir(workspace.path())
        .output()
        .unwrap();
    assert!(run.status.success(), "{run:?}");
    assert_eq!(run.stdout, b"12\n");
    assert_eq!(fs::read(root.join("depbolt.lock")).unwrap(), lockfile);

    fs::write(
        &manifest,
        adapted.replace("[adapters.headers]", "[adapters.unknown]"),
    )
    .unwrap();
    let output = invoke(&["build", "--allow-package-builds"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("absent from the dependency graph"));
    assert!(!String::from_utf8_lossy(&output.stdout).contains("PACKAGE_SCRIPT_RAN"));

    fs::write(&manifest, &adapted).unwrap();
    fs::write(
        headers.join("depbolt.toml"),
        r#"schema-version = 1
[package]
name = "headers"
version = "0.1.0"
[build]
kind = "header-only"
cpp-standard = 20
include-dir = "single_include"
"#,
    )
    .unwrap();
    let output = invoke(&["build", "--allow-package-builds"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("adapter conflicts with the package manifest")
    );
    assert!(!String::from_utf8_lossy(&output.stdout).contains("PACKAGE_SCRIPT_RAN"));
    assert_eq!(fs::read(root.join("depbolt.lock")).unwrap(), lockfile);
}

#[test]
#[ignore = "requires installed GCC, CMake, and Ninja"]
fn run_builds_and_forwards_arguments_streams_and_exit_status() {
    use std::io::Write;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::process::ExitStatusExt;
    use std::process::Stdio;

    let root = tempfile::tempdir().unwrap();
    create_project(root.path());
    let source = root.path().join("src/main.cpp");
    fs::write(
        &source,
        r#"#include <csignal>
#include <filesystem>
#include <iostream>
#include <string>
#include <fcntl.h>
#include <sys/file.h>
#include <unistd.h>

int main(int argc, char** argv) {
    int project = open("..", O_RDONLY | O_DIRECTORY);

    if (project < 0 || flock(project, LOCK_EX | LOCK_NB) != 0) {
        return 99;
    }

    close(project);

    if (argc == 2 && std::string(argv[1]) == "signal") {
        std::raise(SIGTERM);
    }

    std::string input;
    std::getline(std::cin, input);
    std::cout << "APP_CWD=" << std::filesystem::current_path().string() << '\n';

    for (int i = 1; i < argc; ++i) {
        std::cout << "APP_ARG=" << argv[i] << '\n';
    }

    std::cout << "APP_INPUT=" << input << '\n';
    std::cerr << "APP_STDERR\n";
    return 37;
}
"#,
    )
    .unwrap();
    let start = root.path().join("src");
    let mut child = command(&start)
        .args([
            "run",
            "--",
            "two words",
            "",
            "--allow-package-builds",
            "--release",
            "--",
        ])
        .arg(std::ffi::OsStr::from_bytes(b"non-utf8-\xff"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"input line\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(37), "{output:?}");
    let expected = format!(
        "APP_CWD={}\nAPP_ARG=two words\nAPP_ARG=\nAPP_ARG=--allow-package-builds\nAPP_ARG=--release\nAPP_ARG=--\n",
        start.display()
    );
    let mut expected = expected.into_bytes();
    expected.extend_from_slice(b"APP_ARG=non-utf8-\xff\nAPP_INPUT=input line\n");
    assert!(output.stdout.ends_with(&expected), "{output:?}");
    assert!(output.stderr.ends_with(b"APP_STDERR\n"), "{output:?}");

    let output = command(&start)
        .args(["run", "--", "signal"])
        .output()
        .unwrap();
    assert_eq!(output.status.signal(), Some(15), "{output:?}");

    fs::write(&source, "int main() {\n    invalid_cpp();\n}\n").unwrap();
    let output = command(&start).arg("run").output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("APP_CWD="));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("APP_STDERR"));
}

#[test]
#[ignore = "requires installed GCC, CMake, and Ninja"]
fn test_runs_managed_ctest_scripts_and_reports_failures() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path().join("project with spaces");
    fs::create_dir(&root).unwrap();
    create_project(&root);
    let native = "message(FATAL_ERROR \"native CMake file must be preserved\")\n";
    fs::write(root.join("CMakeLists.txt"), native).unwrap();
    let invoke = || command(&root.join("src")).arg("test").output().unwrap();

    let output = invoke();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("app_starts"));

    let source = root.join("src/main.cpp");
    fs::write(
        &source,
        "#include <iostream>\n\nint main() {\n    std::cout << \"expected application output\\n\";\n    return 3;\n}\n",
    )
    .unwrap();
    let output = invoke();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("expected application output"));

    let tests = root.join("tests");
    fs::create_dir(&tests).unwrap();
    fs::write(
        tests.join("application output.cmake"),
        r#"execute_process(COMMAND "${DEPBOLT_EXECUTABLE}"
    RESULT_VARIABLE status
    OUTPUT_VARIABLE output)
if(NOT status EQUAL 3 OR NOT output STREQUAL "expected application output\n")
    message(FATAL_ERROR "Unexpected application result: ${status}, ${output}")
endif()
"#,
    )
    .unwrap();
    let second = tests.join("second.cmake");
    fs::write(
        &second,
        "message(FATAL_ERROR \"intentional test failure\")\n",
    )
    .unwrap();
    let output = build(&root);
    assert!(output.status.success(), "{output:?}");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("intentional test failure"));

    let output = invoke();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("application output.cmake"), "{stdout}");
    assert!(stdout.contains("second.cmake"), "{stdout}");
    assert!(stdout.contains("intentional test failure"), "{stdout}");
    assert!(!stdout.contains("app_starts"), "{stdout}");

    fs::write(&second, "message(STATUS \"second test passed\")\n").unwrap();
    let output = invoke();
    assert!(output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("0 tests failed out of 2"),
        "{output:?}"
    );

    fs::remove_file(second).unwrap();
    let output = invoke();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("application output.cmake"), "{stdout}");
    assert!(!stdout.contains("second.cmake"), "{stdout}");

    fs::write(&source, "int main() {\n    invalid_cpp();\n}\n").unwrap();
    let output = invoke();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("Start 1:"));
    assert_eq!(
        fs::read_to_string(root.join("CMakeLists.txt")).unwrap(),
        native
    );
}

#[test]
fn clean_removes_only_owned_build_artifacts_without_tools_or_cache() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    create_project(root.path());
    let managed = root.path().join(".depbolt");
    let build = managed.join("build");
    let cache = root.path().join("cache");
    let native = root.path().join("native-build");
    let lockfile = root.path().join("depbolt.lock");
    fs::create_dir(&cache).unwrap();
    fs::create_dir(&native).unwrap();
    fs::write(cache.join("keep"), "cached source").unwrap();
    fs::write(native.join("keep"), "native artifact").unwrap();
    fs::write(&lockfile, "invalid lockfile is irrelevant to clean").unwrap();
    let invoke = || {
        command(&root.path().join("src"))
            .env("PATH", "")
            .env("XDG_CACHE_HOME", &cache)
            .env_remove("HOME")
            .arg("clean")
            .output()
            .unwrap()
    };

    let output = invoke();
    assert!(output.status.success(), "{output:?}");
    assert!(!managed.exists());

    fs::create_dir_all(build.join("debug/work")).unwrap();
    fs::write(managed.join(".owner"), "depbolt-build-v1\n").unwrap();
    fs::write(managed.join("keep"), "managed sibling").unwrap();
    fs::write(build.join("debug/work/app"), "compiled executable").unwrap();
    symlink(&native, build.join("external-link")).unwrap();
    let manifest = fs::read(root.path().join("depbolt.toml")).unwrap();
    let cmake = fs::read(root.path().join("CMakeLists.txt")).unwrap();
    let output = invoke();
    assert!(output.status.success(), "{output:?}");
    assert!(!build.exists());
    assert_eq!(
        fs::read_to_string(managed.join(".owner")).unwrap(),
        "depbolt-build-v1\n"
    );
    assert_eq!(
        fs::read_to_string(managed.join("keep")).unwrap(),
        "managed sibling"
    );
    assert_eq!(
        fs::read_to_string(cache.join("keep")).unwrap(),
        "cached source"
    );
    assert_eq!(
        fs::read_to_string(native.join("keep")).unwrap(),
        "native artifact"
    );
    assert_eq!(
        fs::read(&lockfile).unwrap(),
        b"invalid lockfile is irrelevant to clean"
    );
    assert_eq!(
        fs::read(root.path().join("depbolt.toml")).unwrap(),
        manifest
    );
    assert_eq!(fs::read(root.path().join("CMakeLists.txt")).unwrap(), cmake);
    assert!(root.path().join("src/main.cpp").is_file());

    let output = invoke();
    assert!(output.status.success(), "{output:?}");
    assert!(!build.exists());
}

#[test]
fn clean_rejects_unowned_directories_and_symlink_roots() {
    use std::os::unix::fs::symlink;

    let workspace = tempfile::tempdir().unwrap();
    let outside = workspace.path().join("outside");
    fs::create_dir_all(outside.join("build")).unwrap();
    fs::write(outside.join("build/keep"), "foreign file").unwrap();
    fs::write(outside.join(".owner"), "depbolt-build-v1\n").unwrap();

    for conflict in [
        "managed symlink",
        "build symlink",
        "owner symlink",
        "wrong owner",
        "missing owner",
        "build file",
    ] {
        let root = tempfile::tempdir().unwrap();
        create_project(root.path());
        let managed = root.path().join(".depbolt");

        if conflict == "managed symlink" {
            symlink(&outside, &managed).unwrap();
        } else {
            fs::create_dir(&managed).unwrap();

            match conflict {
                "owner symlink" => symlink(outside.join(".owner"), managed.join(".owner")).unwrap(),
                "wrong owner" => fs::write(managed.join(".owner"), "foreign owner").unwrap(),
                "missing owner" => {}
                _ => fs::write(managed.join(".owner"), "depbolt-build-v1\n").unwrap(),
            }

            match conflict {
                "build symlink" => symlink(outside.join("build"), managed.join("build")).unwrap(),
                "build file" => fs::write(managed.join("build"), "foreign file").unwrap(),
                _ => {
                    fs::create_dir(managed.join("build")).unwrap();
                    fs::write(managed.join("build/keep"), "foreign file").unwrap();
                }
            }
        }

        let output = command(root.path()).arg("clean").output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{conflict}: {output:?}");
        assert_eq!(
            fs::read_to_string(outside.join("build/keep")).unwrap(),
            "foreign file"
        );

        if conflict == "build file" {
            assert_eq!(
                fs::read_to_string(managed.join("build")).unwrap(),
                "foreign file"
            );
        } else {
            assert_eq!(
                fs::read_to_string(managed.join("build/keep")).unwrap(),
                "foreign file"
            );
        }
    }
}

#[test]
#[ignore = "requires installed GCC, CMake, and Ninja"]
fn debug_and_release_profiles_build_application_and_libraries_separately() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path().join("app");
    let library = workspace.path().join("core");
    let cache = workspace.path().join("cache");
    fs::create_dir(&root).unwrap();
    create_project(&root);
    static_library(
        &library,
        "core",
        "Core",
        "",
        "",
        r#"#include <core.hpp>

int library_profile() {
#ifdef NDEBUG
    return 2;
#else
    return 1;
#endif
}
"#,
    );
    fs::write(library.join("include/core.hpp"), "int library_profile();\n").unwrap();
    let manifest = root.join("depbolt.toml");
    let original = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        original + "\n[dependencies]\ncore = { path = '../core' }\n",
    )
    .unwrap();
    fs::write(
        root.join("src/main.cpp"),
        r#"#include <iostream>
#include <core.hpp>

int main() {
#ifdef NDEBUG
    constexpr int application_profile = 2;
#else
    constexpr int application_profile = 1;
#endif
    std::cout << application_profile << "," << library_profile() << '\n';
}
"#,
    )
    .unwrap();
    let invoke = |args: &[&str]| {
        command(&root)
            .env("XDG_CACHE_HOME", &cache)
            .args(args)
            .output()
            .unwrap()
    };

    let output = invoke(&["update"]);
    assert!(output.status.success(), "{output:?}");
    let lockfile = fs::read(root.join("depbolt.lock")).unwrap();

    let output = invoke(&["build", "--allow-package-builds"]);
    assert!(output.status.success(), "{output:?}");
    let debug = root.join(".depbolt/build/debug/work/bin/app");
    let output = invoke(&["build", "--release", "--allow-package-builds"]);
    assert!(output.status.success(), "{output:?}");
    let release = root.join(".depbolt/build/release/work/bin/app");

    for (binary, expected) in [(&debug, b"1,1\n"), (&release, b"2,2\n")] {
        let output = Command::new(binary).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(&output.stdout, expected);
    }

    let output = invoke(&["run", "--allow-package-builds", "--release"]);
    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.ends_with(b"2,2\n"), "{output:?}");

    fs::create_dir(root.join("tests")).unwrap();
    fs::write(
        root.join("tests/profile.cmake"),
        r#"execute_process(COMMAND "${DEPBOLT_EXECUTABLE}"
    RESULT_VARIABLE status
    OUTPUT_VARIABLE output)
if(NOT status EQUAL 0 OR NOT output STREQUAL "2,2\n")
    message(FATAL_ERROR "Expected Release application and library, got ${output}")
endif()
"#,
    )
    .unwrap();

    let output = invoke(&["test", "--release", "--allow-package-builds"]);
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("profile.cmake"));
    assert_eq!(fs::read(root.join("depbolt.lock")).unwrap(), lockfile);

    let output = Command::new(&debug).output().unwrap();
    assert_eq!(output.stdout, b"1,1\n");

    let output = invoke(&["clean"]);
    assert!(output.status.success(), "{output:?}");
    assert!(!debug.exists());
    assert!(!release.exists());
    assert_eq!(fs::read(root.join("depbolt.lock")).unwrap(), lockfile);
}

#[test]
#[ignore = "requires installed GCC, CMake, and Ninja"]
fn install_preserves_conflicting_entries_and_publishes_executable() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path().join("app");
    let prefix = workspace.path().join("prefix with spaces");
    fs::create_dir(&root).unwrap();
    create_project(&root);
    let manifest = root.join("depbolt.toml");
    let original = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        original.replace(
            "kind = \"executable\"",
            "kind = \"executable\"\ntarget = \"greeting\"",
        ),
    )
    .unwrap();
    let bin = prefix.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let destination = bin.join("greeting");
    let foreign = workspace.path().join("foreign");
    fs::write(&foreign, "outside file").unwrap();
    let invoke = || {
        command(&root.join("src"))
            .arg("install")
            .arg("--prefix")
            .arg(&prefix)
            .output()
            .unwrap()
    };

    for conflict in ["file", "symlink", "directory"] {
        match conflict {
            "file" => fs::write(&destination, "keep existing").unwrap(),
            "symlink" => symlink(&foreign, &destination).unwrap(),
            "directory" => fs::create_dir(&destination).unwrap(),
            _ => unreachable!(),
        }

        let output = invoke();
        assert_eq!(output.status.code(), Some(1), "{conflict}: {output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("greeting"));
        assert_eq!(fs::read_dir(&bin).unwrap().count(), 1);
        assert_eq!(fs::read_to_string(&foreign).unwrap(), "outside file");

        match conflict {
            "file" => {
                assert_eq!(fs::read_to_string(&destination).unwrap(), "keep existing");
                fs::remove_file(&destination).unwrap();
            }

            "symlink" => {
                assert_eq!(fs::read_link(&destination).unwrap(), foreign);
                fs::remove_file(&destination).unwrap();
            }

            "directory" => fs::remove_dir(&destination).unwrap(),
            _ => unreachable!(),
        }
    }

    let output = invoke();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains(destination.to_str().unwrap()));
    assert_eq!(
        fs::metadata(&destination).unwrap().permissions().mode() & 0o777,
        0o755
    );
    let installed = fs::read(&destination).unwrap();
    let output = invoke();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(fs::read(&destination).unwrap(), installed);
    assert_eq!(fs::read_dir(&bin).unwrap().count(), 1);

    let output = command(&root).arg("clean").output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let output = Command::new(&destination)
        .current_dir(workspace.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"Hello, C++!\n");

    fs::write(
        root.join("src/main.cpp"),
        "int main() {\n    invalid_cpp();\n}\n",
    )
    .unwrap();
    let fresh = workspace.path().join("fresh-prefix");
    let output = command(&root)
        .args(["install", "--prefix"])
        .arg(&fresh)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(!fresh.exists());
    assert_eq!(fs::read(&destination).unwrap(), installed);
}

#[test]
#[ignore = "requires installed GCC, CMake, and Ninja"]
fn preserves_registry_config_before_and_after_first_build() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    create_project(root);
    fs::create_dir(root.join(".depbolt")).unwrap();
    let config = root.join(".depbolt/config.toml");
    let input = "[registries.local]\npath = '../package-index'\n";
    fs::write(&config, input).unwrap();
    assert!(command(root).arg("clean").status().unwrap().success());
    let output = build(root);
    assert!(output.status.success(), "{output:?}");
    assert!(command(root).arg("clean").status().unwrap().success());
    assert_eq!(fs::read_to_string(config).unwrap(), input);
    assert!(!root.join(".depbolt/build").exists());
}

#[test]
fn locked_offline_build_commands_reject_stale_lockfiles_without_changes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    create_project(root);
    let path = root.join("depbolt.lock");
    let original = "schema-version = 2\n[dependencies]\n[packages]\n";
    fs::write(&path, original).unwrap();
    let manifest = root.join("depbolt.toml");
    let input = fs::read_to_string(&manifest).unwrap();
    fs::write(
        manifest,
        input + "\n[dependencies]\ncore = { path = '../core' }\n",
    )
    .unwrap();

    for name in ["build", "run", "test", "install"] {
        let mut cmd = command(root);
        cmd.args([name, "--offline", "--release", "--locked"]);

        if name == "install" {
            cmd.args(["--prefix", "out"]);
        }

        let output = cmd.output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("does not match"));
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        assert!(!root.join(".depbolt").exists());
    }
}

#[test]
#[ignore = "requires installed GCC, Clang 18+, CMake and Ninja"]
fn compiler_selection_reaches_library_and_application_and_keeps_separate_builds() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path().join("app");
    let core = workspace.path().join("core");
    fs::create_dir(&root).unwrap();
    create_project(&root);
    static_library(
        &core,
        "core",
        "Core",
        "",
        "",
        r#"bool library_uses_clang() {
#ifdef __clang__
    return true;
#else
    return false;
#endif
}
"#,
    );
    fs::write(
        core.join("include/core.hpp"),
        "bool library_uses_clang();\n",
    )
    .unwrap();
    let manifest = root.join("depbolt.toml");
    let original = fs::read_to_string(&manifest).unwrap();
    fs::write(
        manifest,
        original + "\n[dependencies]\ncore = { path = '../core' }\n",
    )
    .unwrap();
    fs::write(
        root.join("src/main.cpp"),
        r#"#include <core.hpp>
#include <iostream>

int main() {
#ifdef __clang__
    constexpr bool clang = true;
#else
    constexpr bool clang = false;
#endif

    std::cout << (clang ? "clang" : "gcc") << '\n';
    return clang == library_uses_clang() ? 0 : 1;
}
"#,
    )
    .unwrap();

    let invoke = |args: &[&str]| {
        let output = command(&root)
            .env("XDG_CACHE_HOME", workspace.path().join("cache"))
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        output
    };

    invoke(&["update"]);
    let lock = fs::read(root.join("depbolt.lock")).unwrap();
    let gcc = invoke(&["build", "--allow-package-builds"]);
    let clang = invoke(&["build", "--compiler", "clang", "--allow-package-builds"]);
    let ids = |output: &Output| {
        String::from_utf8_lossy(&output.stderr)
            .lines()
            .filter(|l| l.starts_with("Build ID "))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&gcc).len(), 2);
    assert_eq!(ids(&clang).len(), 2);
    assert!(ids(&gcc).iter().zip(ids(&clang)).all(|(a, b)| *a != b));
    let output = invoke(&["run", "--allow-package-builds", "--compiler", "gcc"]);
    assert!(output.stdout.ends_with(b"gcc\n"), "{output:?}");

    for (profile, expected) in [("debug", "gcc\n"), ("clang/debug", "clang\n")] {
        let executable = root
            .join(".depbolt/build")
            .join(profile)
            .join("work/bin/app");
        let output = Command::new(executable).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, expected.as_bytes());
    }

    assert_eq!(fs::read(root.join("depbolt.lock")).unwrap(), lock);
}

#[test]
#[ignore = "requires installed GCC, CMake and Ninja"]
fn custom_profile_separates_flags_and_ignores_dependency_profiles() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path().join("app");
    let core = workspace.path().join("core");
    fs::create_dir(&root).unwrap();
    create_project(&root);
    static_library(
        &core,
        "core",
        "Core",
        "",
        "",
        r#"int answer() {
    return VALUE;
}
"#,
    );
    fs::write(core.join("include/core.hpp"), "int answer();\n").unwrap();
    let library = core.join("depbolt.toml");
    let original = fs::read_to_string(&library).unwrap();
    fs::write(
        library,
        original + "\n[profile.checked]\ninherits = 'debug'\ncxxflags = ['-DVALUE=0']\n",
    )
    .unwrap();
    let manifest = root.join("depbolt.toml");
    let original = fs::read_to_string(&manifest).unwrap();
    let configure = |value| {
        fs::write(
            &manifest,
            format!(
                "{original}\n[dependencies]\ncore = {{ path = '../core' }}\n\
            [profile.checked]\ninherits = 'release'\n\
            cxxflags = ['-O1', '-DVALUE={value}', '-D', 'FIRST', '-D', 'SECOND']\n\
            ldflags = ['-Wl,-Map,program.map']\n"
            ),
        )
        .unwrap();
    };
    fs::write(
        root.join("src/main.cpp"),
        r#"#include <core.hpp>
#include <iostream>

#if !defined(NDEBUG) || !defined(FIRST) || !defined(SECOND)
#error Missing release or profile flags
#endif

int main() {
    std::cout << VALUE << "," << answer() << '\n';
}
"#,
    )
    .unwrap();
    let invoke = |args: &[&str]| {
        let output = command(&root)
            .env("XDG_CACHE_HOME", workspace.path().join("cache"))
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        output
    };

    configure(41);
    invoke(&["update"]);
    let lock = fs::read(root.join("depbolt.lock")).unwrap();

    for value in [41, 42] {
        configure(value);
        let output = invoke(&["run", "--profile", "checked", "--allow-package-builds"]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let diagnostic = stderr
            .lines()
            .find(|line| line.contains("profile.checked.ldflags[0]"))
            .unwrap();
        assert!(diagnostic.contains("-Wl,") && !diagnostic.contains("program.map"));
        assert!(
            output
                .stdout
                .ends_with(format!("{value},{value}\n").as_bytes()),
            "{output:?}"
        );
    }

    invoke(&[
        "install",
        "--profile",
        "checked",
        "--prefix",
        "local",
        "--allow-package-builds",
    ]);
    let installed = Command::new(root.join("local/bin/app")).output().unwrap();
    assert_eq!(installed.stdout, b"42,42\n");
    assert_eq!(fs::read(root.join("depbolt.lock")).unwrap(), lock);
    let work = root.join(".depbolt/build/profiles/checked/work");
    assert!(work.join("program.map").metadata().unwrap().len() > 0);
    let ninja = fs::read_to_string(work.join("build.ninja")).unwrap();
    let compile = ninja
        .lines()
        .find(|line| line.contains("-DVALUE=42"))
        .unwrap();
    assert!(
        compile.contains("-O1") && !compile.contains("program.map"),
        "{compile}"
    );
    let link = ninja
        .lines()
        .find(|line| line.contains("LINK_FLAGS ="))
        .unwrap();
    assert!(
        link.contains("program.map") && !link.contains("-DVALUE"),
        "{link}"
    );
}

#[test]
#[ignore = "requires installed GCC, CMake and Ninja"]
fn shared_libraries_keep_transitive_sonames_after_relocation() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    create_project(root);

    for (name, package, deps, cmake, code) in [
        (
            "core",
            "Core",
            "",
            "set_target_properties(core PROPERTIES VERSION 2.1 SOVERSION 2)",
            "int core() {\n    return 42;\n}\n",
        ),
        (
            "wrapper",
            "Wrapper",
            "core={path='../core', linkage='shared'}",
            "target_link_libraries(wrapper PRIVATE Core::core)",
            "int core();\n\nint wrapper() {\n    return core();\n}\n",
        ),
    ] {
        let path = root.join(name);
        static_library(&path, name, package, deps, cmake, code);
        let manifest = path.join("depbolt.toml");
        let text = fs::read_to_string(&manifest).unwrap();
        fs::write(
            manifest,
            text.replace("[build]", "[build]\nlinkage=['shared']"),
        )
        .unwrap();
        let config = path.join("CMakeLists.txt");
        let text = fs::read_to_string(&config).unwrap();
        fs::write(
            config,
            text.replace(" STATIC ", " ")
                .replace("ARCHIVE DESTINATION", "LIBRARY DESTINATION"),
        )
        .unwrap();
    }

    let manifest = root.join("depbolt.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(
        manifest,
        text + "\n[dependencies]\nwrapper={path='wrapper',linkage='shared'}\n",
    )
    .unwrap();
    fs::write(
        root.join("src/main.cpp"),
        "int wrapper();\n\nint main() {\n    return wrapper() == 42 ? 0 : 1;\n}\n",
    )
    .unwrap();
    let invoke = |args: &[&str]| {
        command(root)
            .args(args)
            .env("XDG_CACHE_HOME", root.join("cache"))
            .env_remove("LD_LIBRARY_PATH")
            .output()
            .unwrap()
    };
    let install = ["install", "--allow-package-builds", "--prefix", "prefix"];
    let prefix = root.join("prefix");
    fs::create_dir_all(prefix.join("lib")).unwrap();
    let conflict = prefix.join("lib/libwrapper.so");
    fs::write(&conflict, "keep").unwrap();

    for args in [&["update"][..], &["run", "--allow-package-builds"]] {
        let output = invoke(args);
        assert!(output.status.success(), "{output:?}");
    }

    let output = invoke(&install);
    assert!(!output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(&conflict).unwrap(), "keep");
    assert!(!prefix.join("lib/libcore.so.2").exists());
    assert!(!prefix.join("bin/app").exists());
    fs::remove_file(conflict).unwrap();
    let output = invoke(&install);
    assert!(output.status.success(), "{output:?}");
    let report = String::from_utf8_lossy(&output.stderr);
    assert!(report.contains("Cache hit core"), "{report}");
    assert!(report.contains("Cache hit wrapper"), "{report}");
    let moved = root.join("moved");
    fs::rename(prefix, &moved).unwrap();
    assert!(invoke(&["clean"]).status.success());
    let run = || {
        Command::new(moved.join("bin/app"))
            .env_remove("LD_LIBRARY_PATH")
            .output()
            .unwrap()
    };
    let output = run();
    assert!(output.status.success(), "{output:?}");
    fs::remove_file(moved.join("lib/libcore.so.2")).unwrap();
    let output = run();
    assert!(!output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("libcore.so.2"));
}

#[test]
fn rejects_invalid_target_blocks_before_resolution() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    create_project(root);
    let path = root.join("depbolt.toml");
    let base = fs::read_to_string(&path).unwrap();

    for (block, message) in [
        ("[target.linux-x64]", "unknown field"),
        ("[target.linux]\nsources=['src/../other.cpp']", "relative"),
        (
            "[target.linux]\nsources=['src/a.cpp','src/a.cpp']",
            "duplicate source",
        ),
        (
            "[target.linux]\nsources=['src/missing.cpp']",
            "regular target source",
        ),
        (
            "[target.linux-aarch64.dependencies]\nbad={path='/tmp'}",
            "relative",
        ),
        (
            "[dependencies]\nlib={path='lib'}\n[target.linux.dependencies]\nlib={path='other'}",
            "duplicate active",
        ),
    ] {
        fs::write(&path, format!("{base}\n{block}\n")).unwrap();
        let output = build(root);
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(message),
            "{block}: {output:?}"
        );
        assert!(!root.join(".depbolt").exists());
    }
}

#[test]
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[ignore = "requires installed GCC, CMake and Ninja"]
fn target_selection_and_transitive_build_ids_agree() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    create_project(root);
    let path = root.join("depbolt.toml");
    let base = fs::read_to_string(&path).unwrap();
    let manifest = base
        + r#"
[target.linux]
sources = ["src/linux.cpp"]

[target.linux-x86_64.dependencies]
api = { path = "api" }

[target.linux-aarch64]
sources = ["src/arm.cpp", "src/absent.cpp"]

[target.linux-aarch64.dependencies]
missing = { path = "missing" }
"#;
    fs::write(&path, &manifest).unwrap();

    for (name, deps) in [
        ("api", "[target.linux.dependencies]\nleaf={path='../leaf'}"),
        ("leaf", ""),
    ] {
        fs::create_dir(root.join(name)).unwrap();
        fs::write(
            root.join(name).join("depbolt.toml"),
            format!(
                r#"schema-version=1
[package]
name="{name}"
version="1.0.0"
[build]
kind="header-only"
include-dir="."
cpp-standard=20
{deps}
"#
            ),
        )
        .unwrap();
    }

    fs::write(
        root.join("src/main.cpp"),
        "int answer();\n\nint main() {\n    return answer() == 42 ? 0 : 1;\n}\n",
    )
    .unwrap();
    fs::write(
        root.join("src/linux.cpp"),
        "#include <leaf.hpp>\n\nint answer() {\n    return value;\n}\n",
    )
    .unwrap();
    let arm = root.join("src/arm.cpp");
    fs::write(&arm, "#error wrong target").unwrap();
    let header = root.join("leaf/leaf.hpp");
    fs::write(&header, "constexpr int value = 42;").unwrap();
    let update = command(root)
        .args(["update", "--offline"])
        .output()
        .unwrap();
    assert!(update.status.success(), "{update:?}");
    let lock = fs::read_to_string(root.join("depbolt.lock")).unwrap();
    assert!(lock.contains("leaf") && !lock.contains("missing"));

    let ids = |args: &[&str]| {
        let output = command(root)
            .args(["run", "--locked", "--offline"])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let ids = String::from_utf8(output.stderr)
            .unwrap()
            .lines()
            .filter(|s| s.starts_with("Build ID "))
            .map(str::to_owned)
            .collect::<Vec<_>>();
        assert_eq!(ids.len(), 3);
        ids
    };

    let original = ids(&[]);
    fs::write(arm, "#error still inactive").unwrap();
    assert_eq!(ids(&[]), original);

    for changed in [ids(&["--release"]), {
        fs::write(header, "constexpr int value = 40 + 2;").unwrap();
        ids(&[])
    }] {
        assert!(original.iter().zip(changed).all(|(a, b)| *a != b));
    }

    let stale_manifest = manifest.replace("api = { path = \"api\" }", "");
    fs::write(path, stale_manifest).unwrap();
    let stale = build(root);
    assert!(!stale.status.success());
    assert!(
        String::from_utf8_lossy(&stale.stderr).contains("run update"),
        "{stale:?}"
    );
    assert_eq!(fs::read_to_string(root.join("depbolt.lock")).unwrap(), lock);
}

#[test]
#[ignore = "requires installed GCC, CMake and Ninja"]
fn changed_environment_flags_reach_the_application() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    create_project(root);
    fs::write(
        root.join("src/main.cpp"),
        r#"#include <iostream>

#ifndef VALUE
#define VALUE 0
#endif

int main() {
    std::cout << VALUE << '\n';
}
"#,
    )
    .unwrap();
    let mut ids = Vec::new();

    for value in [41, 42, 0, 41] {
        let mut run = command(root);
        run.arg("run").env_remove("CXXFLAGS").env_remove("LDFLAGS");

        if value != 0 {
            run.env("CXXFLAGS", format!("-DVALUE={value}"))
                .env("LDFLAGS", format!("-Wl,-Map,{value}.map"));
        }

        let output = run.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(
            output.stdout.ends_with(format!("{value}\n").as_bytes()),
            "{output:?}"
        );
        let debug = root.join(".depbolt/build/debug");

        if value != 0 {
            assert!(debug.join(format!("work/{value}.map")).is_file());
        }

        ids.push(fs::read_to_string(debug.join("configure/build-id")).unwrap());
    }

    assert_ne!(ids[0], ids[1]);
    assert_ne!(ids[1], ids[2]);
    assert_eq!(ids[0], ids[3]);
}

#[test]
#[ignore = "requires installed GCC, CMake, and Ninja"]
fn adapter_graph_propagates_interface_options_and_reports_failures() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path().join("app");
    let api = workspace.path().join("api");
    let core = workspace.path().join("core");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&api).unwrap();
    create_project(&root);
    let config = api.join("CMakeLists.txt");
    let recipe = r#"cmake_minimum_required(VERSION 3.20)
project(Api LANGUAGES CXX)
find_package(Core CONFIG REQUIRED)
add_library(api INTERFACE)
target_link_libraries(api INTERFACE Core::core)
if(ENABLE_VALUE)
    target_compile_definitions(api INTERFACE VALUE=42)
endif()
install(TARGETS api EXPORT ApiTargets)
install(EXPORT ApiTargets FILE ApiConfig.cmake NAMESPACE Api:: DESTINATION lib/cmake/Api)
"#;
    fs::write(&config, recipe).unwrap();
    static_library(
        &core,
        "core",
        "Core",
        "",
        "",
        "int core() {\n    return 42;\n}\n",
    );
    fs::remove_file(core.join("depbolt.toml")).unwrap();
    fs::write(
        root.join("src/main.cpp"),
        "int core();\n\nint main() {\n    return core() == VALUE ? 0 : 1;\n}\n",
    )
    .unwrap();
    let path = root.join("depbolt.toml");
    let manifest = fs::read_to_string(&path).unwrap()
        + r#"
[dependencies]
api = { path = "../api" }
core = { path = "../core" }
[adapters.api]
kind = "cmake-interface"
cpp-standard = 20
cmake-package = "Api"
target = "Api::api"
dependencies = ["core"]
cmake-options = { ENABLE_VALUE = true }
[adapters.core]
kind = "cmake-library"
cpp-standard = 20
cmake-package = "Core"
target = "Core::core"
"#;
    fs::write(&path, &manifest).unwrap();
    let invoke = |args: &[&str]| {
        command(&root)
            .env_remove("LD_LIBRARY_PATH")
            .env("XDG_CACHE_HOME", workspace.path().join("cache"))
            .args(args)
            .output()
            .unwrap()
    };
    let update = invoke(&["update", "--offline"]);
    assert!(update.status.success(), "{update:?}");
    let lock = fs::read(root.join("depbolt.lock")).unwrap();
    let args = ["test", "--allow-package-builds", "--locked", "--offline"];

    for (input, message) in [
        (
            manifest.replace("[\"core\"]", "[\"missing\"]"),
            "active direct dependency",
        ),
        (
            manifest.clone() + "dependencies = ['api']",
            "dependency cycle",
        ),
    ] {
        fs::write(&path, input).unwrap();
        let result = invoke(&args);
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(message),
            "{result:?}"
        );
        assert!(!String::from_utf8_lossy(&result.stdout).contains("PACKAGE_SCRIPT_RAN"));
    }

    fs::write(&path, &manifest).unwrap();
    let first = invoke(&args);
    assert!(first.status.success(), "{first:?}");
    let log = root.join(".depbolt/build/debug/logs/api.log");
    assert!(
        fs::read_to_string(&log)
            .unwrap()
            .contains("=== install ===")
    );
    fs::write(
        core.join("library.cpp"),
        "int core() {\n    return 40 + 2;\n}\n",
    )
    .unwrap();
    let second = invoke(&args);
    assert!(second.status.success(), "{second:?}");
    let stderr = String::from_utf8_lossy(&second.stderr);

    if stderr.contains("Cache miss core") {
        assert!(stderr.contains("core: package sources changed"), "{stderr}");
    }

    let api_id = |output: &Output| {
        String::from_utf8_lossy(&output.stderr)
            .lines()
            .find(|line| line.starts_with("Build ID api:"))
            .unwrap()
            .to_owned()
    };
    assert_ne!(api_id(&first), api_id(&second));
    fs::write(
        &config,
        format!("{recipe}\nmessage(FATAL_ERROR \"broken recipe\")"),
    )
    .unwrap();
    let failure = invoke(&args);
    assert!(!failure.status.success());
    assert!(
        String::from_utf8_lossy(&failure.stderr).contains("dependency \"api\": configure failed"),
        "{failure:?}"
    );
    let text = fs::read_to_string(log).unwrap();
    assert!(text.contains("broken recipe") && !text.contains("=== install ==="));
    assert_eq!(fs::read(root.join("depbolt.lock")).unwrap(), lock);
}

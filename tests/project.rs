use depbolt::manifest::{Dependency, GitReference, Manifest};
use depbolt::process;
use depbolt::project::{self, ProjectError};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

const PACKAGE_MANAGER: &str = env!("CARGO_BIN_EXE_depbolt");

#[test]
fn new_creates_a_project_with_a_valid_manifest() {
    let workspace = Workspace::new();
    let output = process::run(
        Command::new(PACKAGE_MANAGER)
            .current_dir(&workspace.0)
            .args(["new", "hello-cpp"]),
    )
    .expect("create project");
    assert_eq!(output.stdout, b"Created project hello-cpp\n");
    assert!(output.stderr.is_empty());

    let project = workspace.0.join("hello-cpp");
    let manifest = Manifest::read(&project).expect("read generated manifest");
    assert_eq!(manifest.name, "hello-cpp");
    assert_eq!(manifest.version.to_string(), "0.1.0");
    assert!(project.join("src/main.cpp").is_file());
    assert!(project.join("CMakeLists.txt").is_file());
}

#[test]
fn new_preserves_existing_targets() {
    let workspace = Workspace::new();
    fs::create_dir(workspace.0.join("existing-dir")).expect("create existing directory");
    let existing_file = workspace.0.join("existing-file");
    fs::write(&existing_file, "keep me").expect("create existing file");

    for name in ["existing-dir", "existing-file"] {
        let output = Command::new(PACKAGE_MANAGER)
            .current_dir(&workspace.0)
            .args(["new", name])
            .output()
            .expect("run depbolt");
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains(name));
    }

    let directory = workspace.0.join("existing-dir");
    assert_eq!(
        fs::read_dir(directory)
            .expect("read existing directory")
            .count(),
        0
    );
    assert_eq!(
        fs::read_to_string(existing_file).expect("read existing file"),
        "keep me"
    );
}

#[test]
fn new_rejects_bad_arguments_before_creating_files() {
    let workspace = Workspace::new();
    for args in [
        &["new"][..],
        &["new", "../outside"][..],
        &["new", "valid", "extra"][..],
    ] {
        let output = Command::new(PACKAGE_MANAGER)
            .current_dir(&workspace.0)
            .args(args)
            .output()
            .expect("run depbolt");
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
    assert_eq!(
        fs::read_dir(&workspace.0)
            .expect("read work directory")
            .count(),
        0
    );
}

#[test]
fn init_uses_the_directory_name_and_keeps_existing_sources() {
    let workspace = Workspace::new();
    let project = workspace.0.join("existing-project");
    fs::create_dir_all(project.join("src")).expect("create project");
    let main = project.join("src/main.cpp");
    let existing_source = "int main() {
    return 0;
}
";
    fs::write(&main, existing_source).expect("write existing source");

    process::run(
        Command::new(PACKAGE_MANAGER)
            .current_dir(&project)
            .arg("init"),
    )
    .expect("initialize project");

    assert_eq!(
        Manifest::read(&project)
            .expect("read project manifest")
            .name,
        "existing-project"
    );
    assert!(project.join("CMakeLists.txt").is_file());
    assert_eq!(
        fs::read_to_string(main).expect("read existing source"),
        existing_source
    );
}

#[test]
fn init_accepts_an_explicit_name_and_leaves_existing_files_intact() {
    let workspace = Workspace::new();
    let project = workspace.0.join("Project With Spaces");
    fs::create_dir(&project).expect("create project");
    let cmake = project.join("CMakeLists.txt");
    fs::write(&cmake, "# existing CMake project\n").expect("write CMake file");

    process::run(
        Command::new(PACKAGE_MANAGER)
            .current_dir(&project)
            .args(["init", "chosen-name"]),
    )
    .expect("initialize project");
    assert!(project.join("src/main.cpp").is_file());

    let output = Command::new(PACKAGE_MANAGER)
        .current_dir(&project)
        .args(["init", "another-name"])
        .output()
        .expect("run init again");
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("depbolt.toml"));
    assert_eq!(
        Manifest::read(&project)
            .expect("read project manifest")
            .name,
        "chosen-name"
    );
    assert_eq!(
        fs::read_to_string(cmake).expect("read existing CMake file"),
        "# existing CMake project\n"
    );
}

#[test]
fn init_rolls_back_its_own_files_on_conflict() {
    let workspace = Workspace::new();
    let conflicting_directory = workspace.0.join("CMakeLists.txt");
    fs::create_dir(&conflicting_directory).expect("create conflicting directory");
    let marker = conflicting_directory.join("keep-me");
    fs::write(&marker, "existing").expect("write marker");

    let output = Command::new(PACKAGE_MANAGER)
        .current_dir(&workspace.0)
        .args(["init", "test-project"])
        .output()
        .expect("run init");
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("CMakeLists.txt"));
    assert!(!workspace.0.join("depbolt.toml").exists());
    assert!(!workspace.0.join("src").exists());
    assert_eq!(fs::read_to_string(marker).expect("read marker"), "existing");
}

#[test]
fn init_rejects_a_symlink_in_place_of_the_source_directory() {
    let workspace = Workspace::new();
    let target = workspace.0.join("target");
    fs::create_dir(&target).expect("create symlink target");
    let src = workspace.0.join("src");
    std::os::unix::fs::symlink(&target, &src).expect("create source symlink");

    let output = Command::new(PACKAGE_MANAGER)
        .current_dir(&workspace.0)
        .args(["init", "test-project"])
        .output()
        .expect("run init");
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("expected a directory"));
    assert!(src.is_symlink());
    assert!(!target.join("main.cpp").exists());
    assert!(!workspace.0.join("depbolt.toml").exists());
}

#[test]
fn finds_the_project_from_its_root_and_from_a_subdirectory() {
    let workspace = Workspace::new();
    process::run(
        Command::new(PACKAGE_MANAGER)
            .current_dir(&workspace.0)
            .args(["new", "hello-cpp"]),
    )
    .expect("create project");
    let root = workspace
        .0
        .join("hello-cpp")
        .canonicalize()
        .expect("resolve project directory");

    for start in [&root, &root.join("src")] {
        let project = project::find_project(start).expect("find project");
        assert_eq!(project.root, root);
        assert_eq!(project.manifest.name, "hello-cpp");
    }
}

#[test]
fn stops_at_the_nearest_manifest_even_if_it_is_invalid() {
    let workspace = Workspace::new();
    let outer = workspace.0.join("outer");
    for (directory, name) in [(&workspace.0, "outer"), (&outer, "inner")] {
        process::run(
            Command::new(PACKAGE_MANAGER)
                .current_dir(directory)
                .args(["new", name]),
        )
        .expect("create project");
    }

    let inner = outer
        .join("inner")
        .canonicalize()
        .expect("resolve project directory");
    let start = inner.join("src");
    assert_eq!(
        project::find_project(&start)
            .expect("find inner project")
            .root,
        inner
    );

    let path = inner.join("depbolt.toml");
    fs::write(&path, "schema-version = 2\n").expect("write invalid manifest");
    let error = project::find_project(&start).expect_err("report invalid inner manifest");
    assert!(matches!(error, ProjectError::Manifest(_)));
    assert!(
        error
            .to_string()
            .contains("inner/depbolt.toml: schema-version:")
    );

    fs::remove_file(&path).expect("remove the invalid test manifest");
    std::os::unix::fs::symlink(outer.join("depbolt.toml"), &path).expect("link outer manifest");
    let error = project::find_project(&start).expect_err("reject a symlink as a manifest");
    assert!(matches!(error, ProjectError::Conflict { path: rejected, .. } if rejected == path));
}

#[test]
fn reports_the_start_directory_when_there_is_no_manifest() {
    let workspace = Workspace::new();
    let root = workspace
        .0
        .canonicalize()
        .expect("resolve project directory");
    let error = project::find_project(&root).expect_err("no project to find");
    assert!(error.to_string().contains("no depbolt.toml found"));
    assert!(matches!(error, ProjectError::NotFound { start } if start == root));
}

#[test]
fn add_updates_the_project_from_a_subdirectory_and_keeps_comments() {
    let workspace = Workspace::new();
    let project = workspace.new_project("hello-cpp");
    let path = project.join("depbolt.toml");
    let original = fs::read_to_string(&path).expect("read manifest text");
    fs::write(&path, format!("# Project notes\n{original}")).expect("add a manifest comment");

    let git = "https://example.org/cpp/demo-core.git";
    let output = process::run(
        Command::new(PACKAGE_MANAGER)
            .current_dir(project.join("src"))
            .args(["add", "demo-core", "--git", git, "--tag", "v0.1.0"]),
    )
    .expect("add dependency");
    assert_eq!(output.stdout, b"Added dependency demo-core\n");

    let updated = fs::read_to_string(&path).expect("read manifest text");
    assert!(updated.starts_with(&format!("# Project notes\n{original}")));
    let manifest = Manifest::read(&project).expect("read project manifest");
    let Dependency::Git(dependency) = &manifest.dependencies["demo-core"] else {
        panic!("expected Git dependency")
    };
    assert_eq!(dependency.git, git);
    assert_eq!(dependency.reference, GitReference::Tag("v0.1.0".into()));

    let output = Command::new(PACKAGE_MANAGER)
        .current_dir(&project)
        .args(["add", "demo-core", "--git", git, "--branch", "main"])
        .output()
        .expect("try to add the same dependency");
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("already exists"));
    assert_eq!(
        fs::read_to_string(&path).expect("read manifest text"),
        updated
    );
}

#[test]
fn add_keeps_the_manifest_unchanged_on_invalid_input() {
    let workspace = Workspace::new();
    let project = workspace.new_project("hello-cpp");
    let path = project.join("depbolt.toml");
    let original = fs::read(&path).expect("read manifest bytes");
    let git = "https://example.org/cpp/demo-core.git";
    for (args, code, message) in [
        (&["add", "demo-core", "--git", git][..], 2, "expected add"),
        (
            &["add", "demo-core", "--git", git, "--commit", "abcd"][..],
            1,
            "dependencies.demo-core.commit",
        ),
    ] {
        let output = Command::new(PACKAGE_MANAGER)
            .current_dir(&project)
            .args(args)
            .output()
            .expect("reject invalid arguments");
        assert_eq!(output.status.code(), Some(code));
        assert!(String::from_utf8_lossy(&output.stderr).contains(message));
        assert_eq!(fs::read(&path).expect("read manifest bytes"), original);
    }
}

#[test]
fn add_keeps_both_updates_when_started_concurrently() {
    let workspace = Workspace::new();
    let project = workspace.new_project("hello-cpp");
    let command = |name| {
        Command::new(PACKAGE_MANAGER)
            .current_dir(&project)
            .args([
                "add",
                name,
                "--git",
                "https://example.org/source.git",
                "--branch",
                "main",
            ])
            .spawn()
            .expect("start add")
    };
    let mut first = command("demo-core");
    let mut second = command("demo-tools");
    assert!(first.wait().expect("wait for first add").success());
    assert!(second.wait().expect("wait for second add").success());

    let manifest = Manifest::read(&project).expect("read project manifest");
    assert_eq!(
        manifest.dependencies.keys().collect::<Vec<_>>(),
        ["demo-core", "demo-tools"]
    );
}

#[test]
fn remove_updates_the_project_from_a_subdirectory_and_keeps_other_entries() {
    let workspace = Workspace::new();
    let project = workspace.new_project("hello-cpp");
    let path = project.join("depbolt.toml");
    let original = fs::read_to_string(&path).expect("read manifest text");
    fs::write(
        &path,
        format!(
            "{original}\n[dependencies]\n\
            demo-core = {{ git = \"https://example.org/core.git\", tag = \"v1\" }}\n\
            demo-tools = {{ git = \"https://example.org/tools.git\", branch = \"main\" }} \
            # keep this\n"
        ),
    )
    .expect("write dependency entries");

    let output = process::run(
        Command::new(PACKAGE_MANAGER)
            .current_dir(project.join("src"))
            .args(["remove", "demo-core"]),
    )
    .expect("remove dependency");
    assert_eq!(output.stdout, b"Removed dependency demo-core\n");
    assert!(output.stderr.is_empty());

    let manifest = Manifest::read(&project).expect("read project manifest");
    assert_eq!(manifest.dependencies.len(), 1);
    let Dependency::Git(dependency) = &manifest.dependencies["demo-tools"] else {
        panic!("expected Git dependency")
    };
    assert_eq!(dependency.reference, GitReference::Branch("main".into()),);
    assert!(
        fs::read_to_string(&path)
            .expect("read manifest text")
            .contains("# keep this")
    );

    process::run(
        Command::new(PACKAGE_MANAGER)
            .current_dir(&project)
            .args(["remove", "demo-tools"]),
    )
    .expect("remove the last dependency");
    assert!(
        Manifest::read(&project)
            .expect("read project manifest")
            .dependencies
            .is_empty()
    );
    assert!(
        fs::read_to_string(&path)
            .expect("read manifest text")
            .contains("[dependencies]")
    );
}

#[test]
fn remove_accepts_inline_dependency_tables_and_dotted_keys() {
    let workspace = Workspace::new();
    let project = workspace.new_project("hello-cpp");
    let path = project.join("depbolt.toml");
    let original = fs::read_to_string(&path).expect("read manifest text");

    for fields in [
        r#"dependencies = { demo-core = { git = "example", tag = "v1" } }"#,
        "dependencies.demo-core.git = \"example\"\ndependencies.demo-core.tag = \"v1\"",
    ] {
        fs::write(
            &path,
            original.replace("[package]", &format!("{fields}\n\n[package]")),
        )
        .expect("write dependency entries");
        process::run(
            Command::new(PACKAGE_MANAGER)
                .current_dir(&project)
                .args(["remove", "demo-core"]),
        )
        .expect("remove dependency");
        assert!(
            Manifest::read(&project)
                .expect("read project manifest")
                .dependencies
                .is_empty()
        );
    }
}

#[test]
fn remove_only_deletes_the_requested_vendor_without_loading_registries() {
    let workspace = Workspace::new();
    let project = workspace.new_project("consumer");
    let path = project.join("depbolt.toml");
    let original = fs::read_to_string(&path).unwrap();
    let deps = "[dependencies]\n'one/lib' = '^1.0.0'\n'two/lib' = '^1.0.0'";
    fs::write(&path, format!("{original}\n{deps}\n")).unwrap();
    process::run(
        Command::new(PACKAGE_MANAGER)
            .current_dir(&project)
            .args(["remove", "one/lib"]),
    )
    .expect("remove qualified dependency");
    let manifest = Manifest::read(&project).unwrap();
    assert_eq!(manifest.dependencies.len(), 1);
    assert!(manifest.dependencies.contains_key("two/lib"));
}

#[test]
fn remove_keeps_the_manifest_unchanged_on_failure() {
    let workspace = Workspace::new();
    let project = workspace.new_project("hello-cpp");
    let path = project.join("depbolt.toml");
    let original = fs::read(&path).expect("read manifest bytes");

    for (args, code, message) in [
        (
            &["remove", "missing"][..],
            1,
            "dependency \"missing\" not found",
        ),
        (&["remove"][..], 2, "expected a dependency name"),
        (
            &["remove", "demo-core", "extra"][..],
            2,
            "unexpected extra argument",
        ),
        (&["remove", "../demo-core"][..], 2, "invalid project name"),
    ] {
        let output = Command::new(PACKAGE_MANAGER)
            .current_dir(&project)
            .args(args)
            .output()
            .expect("reject remove invocation");
        assert_eq!(output.status.code(), Some(code));
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains(message));
        assert_eq!(fs::read(&path).expect("read manifest bytes"), original);
    }
}

struct Workspace(PathBuf);

impl Workspace {
    fn new() -> Self {
        let output =
            process::run(Command::new("mktemp").arg("-d")).expect("create temporary workspace");
        let path = String::from_utf8(output.stdout).expect("temporary path is UTF-8");
        Self(PathBuf::from(path.trim_end_matches('\n')))
    }

    fn new_project(&self, name: &str) -> PathBuf {
        process::run(
            Command::new(PACKAGE_MANAGER)
                .current_dir(&self.0)
                .args(["new", name]),
        )
        .expect("create project");
        self.0.join(name)
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

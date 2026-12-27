use depbolt::cli_error::CliError;
use depbolt::process::{self, ProcessError};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;

const PACKAGE_MANAGER: &str = env!("CARGO_BIN_EXE_depbolt");

#[test]
fn prints_version_with_or_without_the_version_flag() {
    let expected = concat!("depbolt ", env!("CARGO_PKG_VERSION"), "\n");

    for args in [&[][..], &["--version"][..]] {
        let output = process::run(Command::new(PACKAGE_MANAGER).args(args)).expect("run depbolt");

        assert_eq!(output.status.code(), Some(0));
        assert_eq!(output.stdout, expected.as_bytes());
        assert!(output.stderr.is_empty());
    }
}

#[test]
fn prints_help_on_stdout() {
    let output = process::run(
        Command::new(PACKAGE_MANAGER)
            .env("DEPBOLT_DEFAULT_REGISTRY", "https://runtime.invalid/team")
            .arg("--help"),
    )
    .expect("run depbolt");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        output.stdout,
        format!(concat!(
            "Usage: depbolt [--help | --version]\n",
            "       depbolt new <name>\n",
            "       depbolt init [<name>]\n",
            "       depbolt add <name> --git <repository> (--tag | --branch | --commit) <reference>\n",
            "       depbolt permissions list | grant <vendor/name> | revoke <vendor/name>\n",
            "       depbolt add <vendor/name> --version <requirement> [--offline]\n",
            "       depbolt update --incremental --offline\n",
            "       depbolt add <name> --path <directory>\n",
            "       depbolt remove <name>\n",
            "       depbolt update [<name>] [--locked] [--offline]\n",
            "       depbolt trust keys\n",
            "       depbolt trust init <roots> | update | status [--registry <url>]\n",
            "       depbolt search <query> [--registry <url>]\n",
            "       depbolt login --username <user> --password-stdin [--registry <url>]\n",
            "       depbolt logout --username <user> [--registry <url>]\n",
            "       depbolt publish --username <user> [--signing-key <hex>] [--password-stdin] [--registry <url>]\n",
            "       depbolt info <vendor/package> [--registry <url>]\n",
            "       depbolt package [--dry-run]\n",
            "       depbolt fetch [--offline]\n",
            "       depbolt tree\n",
            "       depbolt build [--compiler <gcc|clang>] [--release | --profile <name>] [--allow-package-builds] [--export-compile-commands] [--locked] [--offline]\n",
            "       depbolt run [--compiler <gcc|clang>] [--release | --profile <name>] [--allow-package-builds] [--locked] [--offline] [-- <arguments>...]\n",
            "       depbolt test [--compiler <gcc|clang>] [--release | --profile <name>] [--allow-package-builds] [--export-compile-commands] [--locked] [--offline]\n",
            "       depbolt cache stats | cache clean\n",
            "       depbolt clean\n",
            "       depbolt install --prefix <directory> [--compiler <gcc|clang>] [--release | --profile <name>] [--allow-package-builds] [--locked] [--offline]\n\n",
            "With no arguments, print the version.\n\n",
            "In a directory with depbolt-workspace.toml, build, test and update run for each member.\n\n",
            "Default registry: {}\n\n",
            "Options:\n",
            "  --help     Show this help\n",
            "  --version  Print the version\n"
        ), option_env!("DEPBOLT_DEFAULT_REGISTRY").unwrap_or("https://registry.depbolt.dev/depbolt"))
        .as_bytes()
    );
    assert!(output.stderr.is_empty());
}

#[test]
fn rejects_unknown_or_extra_arguments() {
    let unknown = "Error: unknown argument \"--unknown\". See --help.\n";
    let extra = "Error: unexpected extra argument \"extra\". See --help.\n";
    let literal = "Error: unknown argument \"$HOME and two words\". See --help.\n";

    for (args, expected) in [
        (&["--unknown"][..], unknown),
        (&["--version", "extra"][..], extra),
        (&["--help", "extra"][..], extra),
        (&["package", "--dry-run", "extra"][..], extra),
        (&["fetch", "--offline", "extra"][..], extra),
        (&["tree", "extra"][..], extra),
        (&["update", "fmt", "extra"][..], extra),
        (
            &["update", "--bad"][..],
            "Error: unexpected extra argument \"--bad\". See --help.\n",
        ),
        (&["run", "extra"][..], extra),
        (&["test", "extra"][..], extra),
        (&["clean", "extra"][..], extra),
        (&["build", "--release", "extra"][..], extra),
        (&["run", "--release", "extra"][..], extra),
        (&["test", "--release", "extra"][..], extra),
        (
            &["build", "--release", "--release"][..],
            "Error: unexpected extra argument \"--release\". See --help.\n",
        ),
        (&["test", "--allow-package-builds", "extra"][..], extra),
        (&["run", "--allow-package-builds", "extra"][..], extra),
        (
            &["build", "--"][..],
            "Error: unexpected extra argument \"--\". See --help.\n",
        ),
        (&["$HOME and two words"][..], literal),
    ] {
        let error =
            process::run(Command::new(PACKAGE_MANAGER).args(args)).expect_err("reject arguments");

        let ProcessError::Unsuccessful { output, .. } = &error else {
            panic!("expected an unsuccessful exit, got {error:?}");
        };

        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, expected.as_bytes());
        let tool_error = CliError::Tool(error);
        assert_eq!(tool_error.exit_code(), 1);
        assert!(
            tool_error
                .to_string()
                .contains("failed with exit status: 2")
        );
    }
}

#[test]
fn rejects_missing_or_invalid_install_prefix() {
    let root = tempfile::tempdir().unwrap();

    for args in [
        &["install"][..],
        &["install", "--prefix"][..],
        &["install", "--prefix", ""][..],
        &["install", "--prefix", "--release"][..],
        &["install", "--prefix", "first", "--prefix", "second"][..],
        &["build", "--prefix", "first"][..],
    ] {
        let output = Command::new(PACKAGE_MANAGER)
            .current_dir(root.path())
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty());
    }

    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}

#[test]
fn update_writes_an_empty_lockfile_without_creating_a_cache() {
    let scratch = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(scratch.path()).unwrap().join("project");
    fs::create_dir(&root).unwrap();
    process::run(Command::new(PACKAGE_MANAGER).current_dir(&root).arg("init")).unwrap();
    let cache_home = scratch.path().join("cache");
    let manifest = fs::read(root.join("depbolt.toml")).unwrap();
    let path = root.join("depbolt.lock");
    fs::write(
        &path,
        concat!(
            "schema-version = 1\n\n[dependencies.old]\ngit = '../old'\ntag = 'v1'\n",
            "resolved-commit = '0123456789abcdef0123456789abcdef01234567'\n",
        ),
    )
    .unwrap();
    let output = process::run(
        Command::new(PACKAGE_MANAGER)
            .current_dir(&root)
            .env("XDG_CACHE_HOME", &cache_home)
            .arg("update"),
    )
    .unwrap();
    assert_eq!(
        output.stdout,
        format!("Updated lockfile {}\n", path.display()).as_bytes()
    );
    assert!(output.stderr.is_empty());
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "schema-version = 2\n\n[dependencies]\n\n[packages]\n"
    );
    assert_eq!(fs::read(root.join("depbolt.toml")).unwrap(), manifest);
    assert!(!cache_home.exists());
}

#[test]
fn update_fails_if_neither_cache_environment_path_is_usable() {
    let root = tempfile::tempdir().unwrap();
    process::run(
        Command::new(PACKAGE_MANAGER)
            .current_dir(root.path())
            .args(["init", "demo"]),
    )
    .unwrap();
    let output = Command::new(PACKAGE_MANAGER)
        .current_dir(root.path())
        .env("XDG_CACHE_HOME", "relative-cache")
        .env_remove("HOME")
        .arg("update")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("set XDG_CACHE_HOME or HOME to an absolute path")
    );
    assert!(!root.path().join("depbolt.lock").exists());
}

#[test]
fn reports_an_os_error_when_the_program_cannot_start() {
    // The executable is a file, so a child path under it cannot name a program.
    let invalid_program = Path::new(PACKAGE_MANAGER).join("invalid-program");
    let error =
        process::run(&mut Command::new(&invalid_program)).expect_err("fail to start program");

    let ProcessError::Io { program, source } = &error else {
        panic!("expected an I/O error, got {error:?}");
    };

    assert_eq!(program, invalid_program.as_os_str());
    assert_eq!(source.kind(), ErrorKind::NotADirectory);

    let tool_error = CliError::Tool(error);
    assert_eq!(tool_error.exit_code(), 1);
    assert!(tool_error.to_string().starts_with("could not run "));
    assert!(tool_error.to_string().contains("invalid-program"));
}

#[test]
fn rejects_duplicate_resolution_flags() {
    for command in ["build", "run", "test", "install", "update"] {
        for flag in ["--offline", "--locked"] {
            let output = Command::new(PACKAGE_MANAGER)
                .args([command, flag, flag])
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(2), "{output:?}");
            assert!(String::from_utf8_lossy(&output.stderr).contains(flag));
        }
    }
}

#[test]
fn rejects_missing_unknown_and_duplicate_compilers() {
    for args in [
        &["build", "--compiler"][..],
        &["test", "--compiler", "msvc"],
        &["install", "--compiler", "--prefix", "bin"],
        &["run", "--compiler", "gcc", "--compiler", "clang"],
    ] {
        let output = Command::new(PACKAGE_MANAGER).args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("--compiler"));
    }
}

#[test]
fn rejects_missing_invalid_and_conflicting_profile_options() {
    for args in [
        &["build", "--profile"][..],
        &["test", "--profile", "../debug"],
        &["install", "--profile", "debug", "--release"],
        &["run", "--release", "--profile", "debug"],
        &["build", "--profile", "debug", "--profile", "release"],
    ] {
        let output = Command::new(PACKAGE_MANAGER).args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
    }
}

#[test]
fn cache_commands_work_outside_projects_and_reject_extra_arguments() {
    let root = tempfile::tempdir().unwrap();
    let invoke = |args: &[&str]| {
        Command::new(PACKAGE_MANAGER)
            .current_dir(root.path())
            .env("XDG_CACHE_HOME", root.path())
            .args(args)
            .output()
            .expect("run cache command")
    };

    for action in ["stats", "clean"] {
        let output = invoke(&["cache", action]);
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("0 artifacts (0 bytes)"));
        assert_eq!(invoke(&["cache", action, "extra"]).status.code(), Some(2));
    }

    assert_eq!(invoke(&["cache"]).status.code(), Some(2));
    assert_eq!(invoke(&["cache", "unknown"]).status.code(), Some(2));
    assert!(!root.path().join("depbolt").exists());
}

#[test]
fn rejects_registry_usage_without_echoing_secrets_or_contacting_zot() {
    for args in [
        &["search", " "][..],
        &["info", "unqualified"],
        &["login", "--username", "alice"],
        &["logout", "--username", "alice", "--password-stdin"],
        &[
            "publish",
            "--username",
            "alice",
            "--password",
            "test-secret",
        ],
        &["publish", "--username", "alice:test-secret"],
    ] {
        let output = Command::new(PACKAGE_MANAGER).args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(!String::from_utf8_lossy(&output.stderr).contains("test-secret"));
    }
}

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{self, PathBuf};
use std::process::{Command, Output};

use semver::Version;

use crate::process;

/// The selected executable and its reported version.
#[derive(Debug)]
pub struct Tool {
    pub path: PathBuf,
    pub version: Version,
}

/// Supported Linux C++ compiler families.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Compiler {
    #[default]
    Gcc,
    Clang,
}

/// The installed tools required for a managed C++20 build.
#[derive(Debug)]
pub struct Toolchain {
    pub family: Compiler,
    pub compiler: Tool,
    /// C driver selected from the same family as the C++ driver.
    pub c_compiler: Tool,
    /// Identity of the default C++20 standard library headers.
    pub standard_library: String,
    pub cmake: Tool,
    pub ninja: Tool,
}

impl Toolchain {
    pub(super) fn tools(&self) -> [&Tool; 4] {
        [&self.compiler, &self.c_compiler, &self.cmake, &self.ninja]
    }

    /// Finds GCC, CMake, and Ninja on PATH and validates their minimum versions.
    ///
    /// Returns an error if a tool is missing, its version query fails, or its
    /// reported version is invalid or too old. No build steps are executed.
    pub fn detect() -> io::Result<Self> {
        Self::detect_for(Compiler::Gcc)
    }

    /// Finds the C and C++ drivers, default C++ standard library, CMake and Ninja.
    ///
    /// Returns an error for missing, unsupported or failing tools or headers.
    pub fn detect_for(family: Compiler) -> io::Result<Self> {
        let search_path = env::var_os("PATH")
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "PATH is not set"))?;
        Self::detect_in_path(&search_path, family)
    }

    fn detect_in_path(search_path: &OsStr, family: Compiler) -> io::Result<Self> {
        let (cxx, c) = match family {
            Compiler::Gcc => ("g++", "gcc"),
            Compiler::Clang => ("clang++", "clang"),
        };
        let compiler = compiler_tool(search_path, family, cxx)?;
        let standard_library = compiler.standard_library()?;
        let c_compiler = compiler_tool(search_path, family, c)?;

        let (path, output) = probe(search_path, "cmake", "--version")?;
        let cmake = Tool::from_version(
            path,
            prefixed_version(&output.stdout, "cmake version "),
            Version::new(3, 20, 0),
        )?;

        let (path, output) = probe(search_path, "ninja", "--version")?;
        let ninja = Tool::from_version(
            path,
            std::str::from_utf8(&output.stdout).ok().map(str::trim),
            Version::new(1, 11, 0),
        )?;

        Ok(Self {
            family,
            standard_library,
            compiler,
            c_compiler,
            cmake,
            ninja,
        })
    }
}

fn compiler_tool(search_path: &OsStr, family: Compiler, name: &str) -> io::Result<Tool> {
    match family {
        Compiler::Gcc => {
            let (path, output) = probe(search_path, name, "-v")?;
            Tool::from_version(
                path,
                prefixed_version(&output.stderr, "gcc version "),
                Version::new(13, 0, 0),
            )
        }

        Compiler::Clang => {
            let (path, output) = probe(search_path, name, "--version")?;
            let version = std::str::from_utf8(&output.stdout)
                .ok()
                .and_then(|text| text.lines().next())
                .and_then(|line| line.split_once("clang version "))
                .filter(|(prefix, _)| prefix.is_empty() || prefix.ends_with(' '))
                .and_then(|(_, rest)| rest.split_whitespace().next());

            Tool::from_version(path, version, Version::new(18, 0, 0))
        }
    }
}

fn library_identity(macros: &str) -> Option<String> {
    let number = |name: &str| {
        macros.lines().find_map(|line| {
            let mut fields = line.split_whitespace();

            if fields.next()? == "#define" && fields.next()? == name {
                return fields.next()?.parse::<u32>().ok();
            }

            None
        })
    };

    if let Some(version) = number("_LIBCPP_VERSION") {
        return Some(format!("libc++ {version}"));
    }

    let release = number("_GLIBCXX_RELEASE")?;
    let date = number("__GLIBCXX__")?;
    Some(format!("libstdc++ {release} ({date})"))
}

impl Tool {
    fn standard_library(&self) -> io::Result<String> {
        let output = Command::new(&self.path)
            .args([
                "-std=c++20",
                "-dM",
                "-E",
                "-x",
                "c++",
                "-include",
                "version",
                "/dev/null",
            ])
            .env("LC_ALL", "C")
            .output()?;

        if !output.status.success() {
            return Err(io::Error::other(format!(
                "{}: C++20 standard library probe failed ({}): {}",
                self.path.display(),
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }

        library_identity(&String::from_utf8_lossy(&output.stdout)).ok_or_else(|| {
            io::Error::other(format!(
                "{}: could not identify C++20 standard library headers",
                self.path.display()
            ))
        })
    }

    fn from_version(path: PathBuf, reported: Option<&str>, minimum: Version) -> io::Result<Self> {
        let version = reported
            .and_then(|value| Version::parse(value).ok())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{}: could not read a valid version", path.display()),
                )
            })?;

        if version < minimum {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "{}: version {version} is too old (requires {minimum} or newer)",
                    path.display()
                ),
            ));
        }

        Ok(Self { path, version })
    }
}

fn find_program(search_path: &OsStr, name: &str) -> io::Result<PathBuf> {
    for directory in env::split_paths(search_path) {
        let candidate = directory.join(name);

        let metadata = match fs::metadata(&candidate) {
            Ok(metadata) => metadata,

            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound
                        | io::ErrorKind::NotADirectory
                        | io::ErrorKind::PermissionDenied
                ) =>
            {
                continue;
            }

            Err(error) => {
                return Err(io::Error::new(
                    error.kind(),
                    format!("{}: {error}", candidate.display()),
                ));
            }
        };

        if metadata.is_file() && metadata.permissions().mode() & 0o111 != 0 {
            return path::absolute(candidate);
        }
    }

    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!("required tool {name:?} not found on PATH"),
    ))
}

fn probe(search_path: &OsStr, name: &str, argument: &str) -> io::Result<(PathBuf, Output)> {
    let path = find_program(search_path, name)?;
    let output =
        process::run(Command::new(&path).arg(argument).env("LC_ALL", "C")).map_err(|error| {
            if let process::ProcessError::Unsuccessful { output, .. } = &error {
                let stderr = String::from_utf8_lossy(&output.stderr);

                if !stderr.trim().is_empty() {
                    return io::Error::other(format!("{error}: {}", stderr.trim()));
                }
            }

            io::Error::other(error)
        })?;
    Ok((path, output))
}

fn prefixed_version<'a>(output: &'a [u8], prefix: &str) -> Option<&'a str> {
    let output = std::str::from_utf8(output).ok()?;
    output.lines().find_map(|line| {
        line.strip_prefix(prefix)
            .and_then(|value| value.split_whitespace().next())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::path::Path;

    // A concurrent fork can briefly inherit a writable script descriptor and
    // cause ETXTBSY when another test executes that script.
    static SCRIPT_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn write_tool(directory: &Path, name: &str, script: &str) {
        let path = directory.join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn supported_tools(directory: &Path) {
        write_tool(
            directory,
            "g++",
            "if [ \"$1\" = '-std=c++20' ]; then printf '#define _GLIBCXX_RELEASE 13\\n#define __GLIBCXX__ 20240904\\n'; exit 0; fi\n\
             [ \"$1\" = '-v' ] && [ \"$LC_ALL\" = 'C' ] && printf 'Target: x86_64-linux-gnu\\ngcc version 13.3.0 (GNU)\\n' >&2",
        );
        symlink("g++", directory.join("gcc")).unwrap();
        write_tool(directory, "clang", "echo 'clang version 18.1.3'");
        write_tool(
            directory,
            "cmake",
            "[ \"$1\" = '--version' ] && printf 'cmake version 3.28.3\\n'",
        );
        write_tool(
            directory,
            "ninja",
            "[ \"$1\" = '--version' ] && printf '1.11.1\\n'",
        );
    }

    #[test]
    fn reports_probe_stderr_and_exit_status() {
        let _guard = SCRIPT_TEST.lock().unwrap();
        let directory = tempfile::tempdir().unwrap();
        write_tool(
            directory.path(),
            "cmake",
            "echo 'missing module' >&2; exit 1",
        );
        let error = probe(directory.path().as_os_str(), "cmake", "--version")
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("missing module") && error.contains("exit status: 1"),
            "{error}"
        );
    }

    #[test]
    fn detects_supported_tools_and_preserves_selected_paths() {
        let _guard = SCRIPT_TEST.lock().expect("toolchain test lock");
        let directory = tempfile::tempdir().unwrap();
        supported_tools(directory.path());
        let first = tempfile::tempdir().unwrap();
        symlink(directory.path().join("g++"), first.path().join("g++")).unwrap();
        fs::write(first.path().join("cmake"), "not executable").unwrap();
        let search_path = env::join_paths([first.path(), directory.path()]).unwrap();
        let toolchain = Toolchain::detect_in_path(&search_path, Compiler::Gcc).unwrap();

        assert_eq!(toolchain.c_compiler.path, directory.path().join("gcc"));
        assert_eq!(toolchain.compiler.path, first.path().join("g++"));
        assert_eq!(toolchain.compiler.version, Version::new(13, 3, 0));
        assert_eq!(toolchain.standard_library, "libstdc++ 13 (20240904)");
        assert_eq!(toolchain.cmake.path, directory.path().join("cmake"));
        assert_eq!(toolchain.cmake.version, Version::new(3, 28, 3));
        assert_eq!(toolchain.ninja.path, directory.path().join("ninja"));
        assert_eq!(toolchain.ninja.version, Version::new(1, 11, 1));
    }

    #[test]
    fn selects_clang_and_detects_its_headers_without_falling_back_to_gcc() {
        let _guard = SCRIPT_TEST.lock().expect("toolchain test lock");
        let directory = tempfile::tempdir().unwrap();
        supported_tools(directory.path());
        let detect = || Toolchain::detect_in_path(directory.path().as_os_str(), Compiler::Clang);
        assert!(detect().unwrap_err().to_string().contains("clang++"));

        for prefix in ["", "Ubuntu "] {
            write_tool(
                directory.path(),
                "clang++",
                &format!(
                    r#"case "$1" in
    --version) echo '{prefix}clang version 18.1.3' ;;
    -std=c++20) echo '#define _LIBCPP_VERSION 180100' ;;
    *) exit 1 ;;
esac"#
                ),
            );
            let tools = detect().unwrap();
            assert_eq!(tools.family, Compiler::Clang);
            assert_eq!(tools.compiler.version, Version::new(18, 1, 3));
            assert_eq!(tools.standard_library, "libc++ 180100");
        }

        for (script, expected) in [
            ("echo 'clang version 17.0.6'", "too old"),
            ("echo 'gcc version 18.0.0'", "valid version"),
            ("echo 'clang version 18.0.0'", "standard library headers"),
        ] {
            write_tool(directory.path(), "clang++", script);
            let error = detect().unwrap_err();
            assert!(error.to_string().contains(expected), "{error}");
        }
    }

    #[test]
    fn rejects_missing_or_old_c_driver() {
        let _guard = SCRIPT_TEST.lock().expect("toolchain test lock");
        let directory = tempfile::tempdir().unwrap();
        supported_tools(directory.path());
        fs::remove_file(directory.path().join("gcc")).unwrap();
        let detect = || Toolchain::detect_in_path(directory.path().as_os_str(), Compiler::Gcc);
        assert!(detect().unwrap_err().to_string().contains("gcc"));
        write_tool(directory.path(), "gcc", "echo 'gcc version 12.0.0' >&2");
        assert!(detect().unwrap_err().to_string().contains("too old"));
    }

    #[test]
    fn reports_missing_tools() {
        let directory = tempfile::tempdir().unwrap();
        let error =
            Toolchain::detect_in_path(directory.path().as_os_str(), Compiler::Gcc).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(error.to_string().contains("g++"));
    }

    #[test]
    fn rejects_old_or_unrecognized_versions() {
        let _guard = SCRIPT_TEST.lock().expect("toolchain test lock");
        for (name, script, expected) in [
            (
                "g++",
                "printf 'gcc version 12.4.0\\n' >&2",
                "requires 13.0.0",
            ),
            (
                "cmake",
                "printf 'cmake version 3.19.9\\n'",
                "requires 3.20.0",
            ),
            ("ninja", "printf '1.10.2\\n'", "requires 1.11.0"),
            (
                "g++",
                "printf 'clang version 18.1.3\\n' >&2",
                "could not read a valid version",
            ),
            (
                "cmake",
                "printf 'unexpected output\\n'",
                "could not read a valid version",
            ),
            (
                "ninja",
                "printf '1.11\\n'",
                "could not read a valid version",
            ),
        ] {
            let directory = tempfile::tempdir().unwrap();
            supported_tools(directory.path());
            write_tool(directory.path(), name, script);
            let error =
                Toolchain::detect_in_path(directory.path().as_os_str(), Compiler::Gcc).unwrap_err();
            assert!(error.to_string().contains(expected), "{name}: {error}");
            assert!(
                error
                    .to_string()
                    .contains(directory.path().join(name).to_str().unwrap())
            );
        }
    }

    #[test]
    fn reports_a_failed_selected_program_instead_of_using_another() {
        let _guard = SCRIPT_TEST.lock().expect("toolchain test lock");
        let directory = tempfile::tempdir().unwrap();
        supported_tools(directory.path());
        let first = tempfile::tempdir().unwrap();
        write_tool(first.path(), "cmake", "exit 7");
        let search_path = env::join_paths([first.path(), directory.path()]).unwrap();
        let error = Toolchain::detect_in_path(&search_path, Compiler::Gcc).unwrap_err();
        assert!(error.to_string().contains("exit status: 7"));
        assert!(
            error
                .to_string()
                .contains(first.path().join("cmake").to_str().unwrap())
        );
    }

    #[test]
    #[ignore = "requires installed GCC, CMake, and Ninja"]
    fn installed_toolchain() {
        let toolchain = Toolchain::detect().unwrap_or_else(|error| panic!("{error}"));
        println!("{toolchain:#?}");
    }
}

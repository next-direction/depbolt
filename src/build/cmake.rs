use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::manifest::Linkage;
use crate::process::{self, ProcessError};
use crate::project::Project;

mod library;
pub(super) use library::{build_root_library, check_library, library_names};

use super::sandbox::{Isolation, Sandbox};
use super::toolchain::Toolchain;
use super::{BuildOptions, BuildPurpose};
use crate::project::profile::Profile;

#[derive(Clone)]
pub(super) struct InstalledLibrary {
    generated: bool,
    options: BTreeMap<String, bool>,
    pub interface: bool,
    pub log: PathBuf,
    pub linkage: Linkage,
    pub package: String,
    pub target: String,
    pub prefix: PathBuf,
}

#[derive(Default)]
pub(super) struct BuildInputs {
    pub isolation: Isolation,
    pub includes: Vec<PathBuf>,
    pub libraries: Vec<InstalledLibrary>,
}

pub(super) fn build_executable(
    toolchain: &Toolchain,
    project: &Project,
    target: &str,
    configuration: &Path,
    work: &Path,
    inputs: &BuildInputs,
    options: BuildOptions<'_>,
) -> io::Result<PathBuf> {
    let name = &project.manifest.name;
    let mut exclusions = String::new();

    for path in &project.manifest.sources.excluded {
        exclusions.push_str(&format!(
            "list(REMOVE_ITEM sources \"${{DEPBOLT_SOURCE_DIR}}/{path}\")\n"
        ));
    }

    let mut contents = format!(
        r#"cmake_minimum_required(VERSION 3.20)
project({name} LANGUAGES CXX)
{flags}
file(GLOB_RECURSE sources LIST_DIRECTORIES false CONFIGURE_DEPENDS
    "${{DEPBOLT_SOURCE_DIR}}/src/*.cpp")
{exclusions}add_executable({target} ${{sources}})
set_property(SOURCE ${{sources}} APPEND PROPERTY OBJECT_DEPENDS "${{CMAKE_CURRENT_SOURCE_DIR}}/build-id")
set_property(TARGET {target} APPEND PROPERTY LINK_DEPENDS "${{CMAKE_CURRENT_SOURCE_DIR}}/build-id")
target_include_directories({target} PRIVATE "${{DEPBOLT_SOURCE_DIR}}/include")
set_target_properties({target} PROPERTIES
    CXX_STANDARD 20
    CXX_STANDARD_REQUIRED ON
    CXX_EXTENSIONS OFF
    RUNTIME_OUTPUT_DIRECTORY "${{CMAKE_BINARY_DIR}}/bin")
"#,
        flags = profile_options(options.profile)
    );
    contents.push_str(&dependency_configuration(inputs, Some(target)));

    if options.purpose == BuildPurpose::Test {
        contents.push_str(&format!(
            r#"
enable_testing()
file(GLOB test_scripts LIST_DIRECTORIES false
    "${{DEPBOLT_SOURCE_DIR}}/tests/*.cmake")
if(test_scripts)
    foreach(script IN LISTS test_scripts)
        get_filename_component(test_name "${{script}}" NAME)
        add_test(NAME "${{test_name}}" COMMAND "${{CMAKE_COMMAND}}"
            "-DDEPBOLT_EXECUTABLE=$<TARGET_FILE:{target}>" -P "${{script}}")
    endforeach()
else()
    add_test(NAME app_starts COMMAND {target})
endif()
"#
        ));
    }

    write_configuration(&configuration.join("CMakeLists.txt"), &contents)?;

    let mut configure = configure_command(toolchain, configuration, work, options.profile);
    // CMake initializes these cache entries from the environment only once.
    configure.args(["-UCMAKE_CXX_FLAGS", "-UCMAKE_EXE_LINKER_FLAGS"]);
    configure.arg(cmake_path("DEPBOLT_SOURCE_DIR:PATH", &project.root));
    add_dependency_arguments(&mut configure, inputs);
    let sandbox =
        Sandbox::application(inputs, work, configuration, &project.root, options.purpose)?;
    run_build_step(&sandbox, &mut configure)?;

    run_build_step(
        &sandbox,
        Command::new(&toolchain.cmake.path)
            .arg("--build")
            .arg(work)
            .arg("--target")
            .arg(target),
    )?;

    let executable = work.join("bin").join(target);

    if !executable.is_file() {
        return Err(io::Error::other(format!(
            "{}: expected built executable",
            executable.display()
        )));
    }

    if options.purpose == BuildPurpose::Test {
        super::runtime::collect(work, inputs)?;
        run_tests(&sandbox, toolchain, work)?;
    }

    Ok(executable)
}

fn run_tests(sandbox: &Sandbox<'_>, toolchain: &Toolchain, work: &Path) -> io::Result<()> {
    run_build_step(
        sandbox,
        Command::new(&toolchain.cmake.path)
            .arg("--build")
            .arg(work)
            .args(["--target", "test"])
            .env("CTEST_OUTPUT_ON_FAILURE", "1"),
    )
}

pub(super) fn build_library(
    toolchain: &Toolchain,
    source: &Path,
    directory: &Path,
    library: &InstalledLibrary,
    inputs: &BuildInputs,
    profile: &Profile,
) -> io::Result<()> {
    fs::create_dir(directory)?;
    let work = directory.join("work");
    let configuration = directory.join("dependencies.cmake");
    let mut contents = profile_options(profile);
    contents.push_str(&dependency_configuration(inputs, None));
    write_configuration(&configuration, &contents)?;

    let mut configure = if library.generated {
        library::generate(directory, library, inputs)?;
        let mut command = configure_command(toolchain, directory, &work, profile);
        command.arg(cmake_path("DEPBOLT_SOURCE_DIR:PATH", source));
        command
    } else {
        configure_command(toolchain, source, &work, profile)
    };
    if !library.generated {
        configure
            .arg(cmake_path(
                "CMAKE_C_COMPILER:FILEPATH",
                &toolchain.c_compiler.path,
            ))
            .arg("-DBUILD_TESTING:BOOL=OFF");
    }

    configure
        .arg(cmake_path("CMAKE_INSTALL_PREFIX:PATH", &library.prefix))
        .arg(cmake_path("CMAKE_PROJECT_INCLUDE:FILEPATH", &configuration))
        .args([
            "-DCMAKE_CXX_STANDARD:STRING=20",
            "-DCMAKE_CXX_STANDARD_REQUIRED:BOOL=ON",
            "-DCMAKE_CXX_EXTENSIONS:BOOL=OFF",
            "-DCMAKE_POSITION_INDEPENDENT_CODE:BOOL=ON",
            "-DCMAKE_INSTALL_RPATH:STRING=$ORIGIN",
            match library.linkage {
                Linkage::Static => "-DBUILD_SHARED_LIBS:BOOL=OFF",
                Linkage::Shared => "-DBUILD_SHARED_LIBS:BOOL=ON",
            },
        ]);

    for (name, enabled) in &library.options {
        let value = if *enabled { "ON" } else { "OFF" };

        configure.arg(format!("-D{name}:BOOL={value}"));
    }

    add_dependency_arguments(&mut configure, inputs);
    let sandbox = if library.generated {
        let mut sandbox = Sandbox::new(inputs, directory, &source.join("src"));
        sandbox.add_source(source.join("include"));
        sandbox
    } else {
        Sandbox::new(inputs, directory, source)
    };
    let mut log = Vec::new();
    let mut step = |phase: &str, command: &mut Command| {
        writeln!(log, "=== {phase} ===")?;
        let result = run_logged(&sandbox, command, &mut log);
        write_configuration_bytes(&library.log, &log)?;
        result.map_err(|error| {
            io::Error::other(format!(
                "{phase} failed: {error} (log {})",
                library.log.display()
            ))
        })
    };
    step("configure", &mut configure)?;
    step(
        "build",
        Command::new(&toolchain.cmake.path)
            .arg("--build")
            .arg(&work),
    )?;
    step(
        "install",
        Command::new(&toolchain.cmake.path)
            .arg("--install")
            .env_remove("DESTDIR")
            .arg(&work)
            .arg("--prefix")
            .arg(&library.prefix),
    )
}

fn configure_command(
    toolchain: &Toolchain,
    source: &Path,
    work: &Path,
    profile: &Profile,
) -> Command {
    let mut configure = Command::new(&toolchain.cmake.path);
    configure
        .arg("-S")
        .arg(source)
        .arg("-B")
        .arg(work)
        .args(["-G", "Ninja"])
        .arg("-DCMAKE_EXPORT_COMPILE_COMMANDS:BOOL=ON")
        .arg("-DCMAKE_CXX_SCAN_FOR_MODULES:BOOL=OFF")
        .arg(format!("-DCMAKE_BUILD_TYPE:STRING={}", profile.cmake_name))
        .arg(cmake_path(
            "CMAKE_CXX_COMPILER:FILEPATH",
            &toolchain.compiler.path,
        ))
        .arg(cmake_path(
            "CMAKE_MAKE_PROGRAM:FILEPATH",
            &toolchain.ninja.path,
        ));
    configure
}

fn add_dependency_arguments(command: &mut Command, inputs: &BuildInputs) {
    for (index, directory) in inputs.includes.iter().enumerate() {
        command.arg(cmake_path(
            &format!("DEPBOLT_INCLUDE_{index}:PATH"),
            directory,
        ));
    }

    for (index, library) in inputs.libraries.iter().enumerate() {
        command.arg(cmake_path(
            &format!("DEPBOLT_PREFIX_{index}:PATH"),
            &library.prefix,
        ));
    }
}

// One SHELL group preserves repeated arguments through CMake's option deduplication.
// Bracket quoting prevents variable expansion when CMake reads the generated file.
fn profile_options(profile: &Profile) -> String {
    let mut contents = String::new();

    for (command, flags) in [
        ("add_compile_options", &profile.cxxflags),
        ("add_link_options", &profile.ldflags),
    ] {
        if flags.is_empty() {
            continue;
        }

        let arguments = flags
            .iter()
            .map(|flag| format!("'{}'", flag.replace('\'', "'\\''")))
            .collect::<Vec<_>>()
            .join(" ");
        let mut equals = String::new();

        while arguments.contains(&format!("]{equals}]")) {
            equals.push('=');
        }

        contents.push_str(&format!(
            "{command}([{equals}[SHELL:{arguments}]{equals}])\n"
        ));
    }

    contents
}

fn dependency_configuration(inputs: &BuildInputs, executable: Option<&str>) -> String {
    let mut contents = String::new();

    for index in 0..inputs.includes.len() {
        let command = match executable {
            Some(target) => format!("target_include_directories({target} PRIVATE"),
            None => "include_directories(".to_owned(),
        };

        contents.push_str(&format!("{command} \"${{DEPBOLT_INCLUDE_{index}}}\")\n"));
    }

    for (index, library) in inputs.libraries.iter().enumerate() {
        let InstalledLibrary {
            package,
            target,
            linkage,
            ..
        } = library;
        let (kind, expected) = match (library.interface, linkage) {
            (true, _) => ("INTERFACE_LIBRARY", "interface"),
            (false, Linkage::Static) => ("STATIC_LIBRARY", "static"),
            (false, Linkage::Shared) => ("SHARED_LIBRARY", "shared"),
        };
        contents.push_str(&format!(
            r#"
unset({package}_DIR CACHE)
unset({package}_DIR)
find_package({package} CONFIG REQUIRED PATHS "${{DEPBOLT_PREFIX_{index}}}" NO_DEFAULT_PATH)
if(NOT TARGET {target})
    message(FATAL_ERROR "CMake package {package} must export target {target}")
endif()
get_target_property(depbolt_type {target} TYPE)
get_target_property(depbolt_imported {target} IMPORTED)
if(NOT depbolt_imported OR NOT depbolt_type STREQUAL "{kind}")
    message(FATAL_ERROR "CMake target {target} must be an imported {expected} library (got ${{depbolt_type}})")
endif()
"#
        ));
    }

    if let Some(executable) = executable {
        if inputs
            .libraries
            .iter()
            .any(|lib| lib.linkage == Linkage::Shared)
        {
            contents.push_str(&format!(
                r#"set_target_properties({executable} PROPERTIES
    BUILD_WITH_INSTALL_RPATH TRUE INSTALL_RPATH "$ORIGIN/../lib")
"#
            ));
        }

        for (index, library) in inputs.libraries.iter().enumerate() {
            if library.linkage == Linkage::Shared {
                let target = &library.target;
                contents.push_str(&format!(
                    r#"file(GENERATE OUTPUT "${{CMAKE_BINARY_DIR}}/runtime-{index}.txt"
    CONTENT "$<TARGET_FILE:{target}>\n$<TARGET_SONAME_FILE_NAME:{target}>")
"#
                ));
            }
        }

        for library in inputs.libraries.iter().rev() {
            contents.push_str(&format!(
                "target_link_libraries({executable} PRIVATE {})\n",
                library.target
            ));
        }
    }

    contents
}

pub(super) fn write_configuration(path: &Path, contents: &str) -> io::Result<()> {
    write_configuration_bytes(path, contents.as_bytes())
}

fn write_configuration_bytes(path: &Path, contents: &[u8]) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.is_file() => {
            return Err(io::Error::other(format!(
                "{}: expected a regular file",
                path.display()
            )));
        }

        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }

    let directory = path.parent().expect("configuration file has a parent");
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    temporary.write_all(contents)?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn cmake_path(key: &str, path: &Path) -> OsString {
    let mut argument = OsString::from(format!("-D{key}="));
    argument.push(path);
    argument
}

fn run_build_step(sandbox: &Sandbox<'_>, command: &mut Command) -> io::Result<()> {
    run_logged(sandbox, command, &mut io::sink())
}

fn run_logged(
    sandbox: &Sandbox<'_>,
    command: &mut Command,
    log: &mut impl Write,
) -> io::Result<()> {
    sandbox.wrap(command)?;
    let result = process::run(command);

    match &result {
        Ok(output) | Err(ProcessError::Unsuccessful { output, .. }) => {
            log.write_all(&output.stdout)?;
            log.write_all(&output.stderr)?;
            io::stdout().write_all(&output.stdout)?;
            io::stderr().write_all(&output.stderr)?;
        }

        Err(error) => writeln!(log, "{error}")?,
    }

    result.map(|_| ()).map_err(io::Error::other)
}

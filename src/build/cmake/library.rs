use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{BuildInputs, InstalledLibrary};
use crate::build::{PackageBuildPermission, ensure_directory, runtime};
use crate::manifest::{BuildKind, Linkage};
use crate::project::Project;

pub(in crate::build) fn library_names(name: &str, kind: &BuildKind) -> (String, String) {
    match kind {
        BuildKind::Library { .. } => {
            let package = format!("depbolt_{}", name.replace('/', "_"));
            let target = format!("{package}::{package}");
            (package, target)
        }
        BuildKind::CmakeLibrary {
            cmake_package,
            target,
            ..
        }
        | BuildKind::CmakeInterface {
            cmake_package,
            target,
            ..
        } => (cmake_package.clone(), target.clone()),
        _ => unreachable!("only compiled packages have CMake names"),
    }
}

impl InstalledLibrary {
    pub(in crate::build) fn new(
        name: &str,
        kind: &BuildKind,
        linkage: Linkage,
        directory: &Path,
        logs: &Path,
    ) -> Self {
        let (package, target) = library_names(name, kind);
        let options = match kind {
            BuildKind::CmakeLibrary { cmake_options, .. }
            | BuildKind::CmakeInterface { cmake_options, .. } => cmake_options.clone(),
            _ => BTreeMap::new(),
        };

        Self {
            generated: matches!(kind, BuildKind::Library { .. }),
            options,
            interface: matches!(kind, BuildKind::CmakeInterface { .. }),
            log: logs.join(format!("{}.log", name.replace('/', "+"))),
            linkage,
            package,
            target,
            prefix: directory.join("install"),
        }
    }
}

pub(in crate::build) fn check_library(
    root: &Path,
    kind: &BuildKind,
    permission: PackageBuildPermission,
    own: bool,
) -> io::Result<()> {
    let generated = matches!(kind, BuildKind::Library { .. });

    if !(own && generated) && permission != PackageBuildPermission::Allow {
        return Err(io::Error::other(
            "CMake package builds require --allow-package-builds",
        ));
    }

    if generated {
        for dir in ["src", "include"] {
            if !root.join(dir).symlink_metadata().is_ok_and(|m| m.is_dir()) {
                return Err(io::Error::other(format!(
                    "expected a regular {dir} directory"
                )));
            }
        }
    } else if !root
        .join("CMakeLists.txt")
        .symlink_metadata()
        .is_ok_and(|m| m.is_file())
    {
        return Err(io::Error::other("expected a regular CMakeLists.txt"));
    }

    Ok(())
}

pub(super) fn generate(
    directory: &Path,
    library: &InstalledLibrary,
    inputs: &BuildInputs,
) -> io::Result<()> {
    let name = &library.package;
    let mut contents = format!(
        r#"cmake_minimum_required(VERSION 3.20)
project({name} LANGUAGES CXX)
file(GLOB_RECURSE sources LIST_DIRECTORIES false "${{DEPBOLT_SOURCE_DIR}}/src/*.cpp")
add_library({name} ${{sources}})
target_compile_features({name} PUBLIC cxx_std_20)
target_include_directories({name} PUBLIC
    "$<BUILD_INTERFACE:${{DEPBOLT_SOURCE_DIR}}/include>"
    "$<INSTALL_INTERFACE:include>")
install(DIRECTORY "${{DEPBOLT_SOURCE_DIR}}/include/" DESTINATION include)
install(TARGETS {name} EXPORT exports ARCHIVE DESTINATION lib LIBRARY DESTINATION lib)
install(EXPORT exports FILE {name}Config.cmake NAMESPACE {name}:: DESTINATION lib/cmake/{name})
"#
    );

    for dependency in inputs.libraries.iter().rev() {
        contents.push_str(&format!(
            "target_link_libraries({name} PUBLIC {})\n",
            dependency.target
        ));
    }

    super::write_configuration(&directory.join("CMakeLists.txt"), &contents)
}

pub(in crate::build) fn build_root_library(
    project: &Project,
    toolchain: &super::Toolchain,
    profile: &Path,
    workspace: &Path,
    mut inputs: BuildInputs,
    mut test_inputs: Option<BuildInputs>,
    options: super::BuildOptions<'_>,
) -> io::Result<PathBuf> {
    let manifest = &project.manifest;
    let tests = project.root.join("tests");
    let testing = options.purpose == super::BuildPurpose::Test;

    if testing && !tests.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err(io::Error::other("expected library tests in tests/*.cpp"));
    }

    let mut prefix = None;
    match &manifest.build {
        BuildKind::HeaderOnly { include_dir } => {
            if let Some(extra) = &mut test_inputs {
                extra.includes.insert(0, project.root.join(include_dir));
            }

            inputs.includes.insert(0, project.root.join(include_dir));
        }
        kind @ (BuildKind::Library { linkage } | BuildKind::CmakeLibrary { linkage, .. }) => {
            let logs = profile.join("logs");
            ensure_directory(&logs)?;
            let dir = workspace.join("_root");
            let library = InstalledLibrary::new(&manifest.name, kind, linkage[0], &dir, &logs);

            if test_inputs
                .as_ref()
                .unwrap_or(&inputs)
                .libraries
                .iter()
                .any(|dep| dep.package == library.package || dep.target == library.target)
            {
                return Err(io::Error::other("duplicate root CMake package or target"));
            }

            super::build_library(
                toolchain,
                &project.root,
                &dir,
                &library,
                &inputs,
                options.profile,
            )?;
            prefix = Some(library.prefix.clone());

            if let Some(extra) = &mut test_inputs {
                extra.libraries.push(library.clone());
            }

            inputs.libraries.push(library);
        }
        _ => unreachable!("expected library root"),
    }

    check_consumer(
        toolchain,
        workspace,
        test_inputs.as_ref().unwrap_or(&inputs),
        options.profile,
        testing.then_some(tests),
    )?;

    if options.export {
        super::super::editor::export(
            &project.root,
            profile,
            test_inputs.as_ref().unwrap_or(&inputs),
            &[
                &workspace.join("_root/work"),
                &workspace.join("_consumer-build"),
            ],
        )?;
    }

    let Some(prefix) = prefix else {
        return Ok(inputs.includes[0].clone());
    };

    let output = profile.join("library");

    if output.try_exists()? {
        ensure_directory(&output)?;
        fs::rename(&output, workspace.join("_previous"))?;
    }

    fs::rename(prefix, &output)?;
    Ok(output)
}

fn check_consumer(
    toolchain: &super::Toolchain,
    workspace: &Path,
    inputs: &BuildInputs,
    profile: &super::Profile,
    tests: Option<PathBuf>,
) -> io::Result<()> {
    let configuration = workspace.join("_consumer");
    let work = workspace.join("_consumer-build");
    fs::create_dir(&configuration)?;
    fs::create_dir(&work)?;
    let mut contents = format!(
        r#"cmake_minimum_required(VERSION 3.20)
project(depbolt_consumer LANGUAGES CXX)
set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)
set(CMAKE_RUNTIME_OUTPUT_DIRECTORY "${{CMAKE_BINARY_DIR}}/bin")
{}
add_executable(probe probe.cpp)
"#,
        super::profile_options(profile)
    );
    contents.push_str(&super::dependency_configuration(inputs, Some("probe")));
    let mut sandbox = super::Sandbox::new(inputs, &work, &configuration);
    let mut configure = super::configure_command(toolchain, &configuration, &work, profile);
    super::add_dependency_arguments(&mut configure, inputs);

    if let Some(ref tests) = tests {
        sandbox.add_source(tests.clone());
        configure.arg(super::cmake_path("DEPBOLT_TEST_DIR:PATH", tests));
        contents.push_str(r#"
enable_testing()
file(GLOB cases LIST_DIRECTORIES false "${DEPBOLT_TEST_DIR}/*.cpp")
if(NOT cases)
    message(FATAL_ERROR "expected library tests in tests/*.cpp")
endif()
set(index 0)
foreach(source IN LISTS cases)
    math(EXPR index "${index} + 1")
    get_filename_component(name "${source}" NAME)
    add_executable(case_${index} "${source}")
    target_include_directories(case_${index} PRIVATE "$<TARGET_PROPERTY:probe,INCLUDE_DIRECTORIES>")
    target_link_libraries(case_${index} PRIVATE "$<TARGET_PROPERTY:probe,LINK_LIBRARIES>")
    set_target_properties(case_${index} PROPERTIES BUILD_WITH_INSTALL_RPATH TRUE INSTALL_RPATH "$ORIGIN/../lib")
    add_test(NAME "${name}" COMMAND case_${index})
endforeach()
"#);
    }

    super::write_configuration(
        &configuration.join("probe.cpp"),
        "int main() {\n\n    return 0;\n}\n",
    )?;
    super::write_configuration(&configuration.join("CMakeLists.txt"), &contents)?;
    super::run_build_step(&sandbox, &mut configure)?;
    super::run_build_step(
        &sandbox,
        Command::new(&toolchain.cmake.path)
            .arg("--build")
            .arg(&work),
    )?;

    if tests.is_some() {
        runtime::collect(&work, inputs)?;
        super::run_tests(&sandbox, toolchain, &work)?;
    }

    Ok(())
}

use std::env;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use super::ProjectError;
use super::manifest::MANIFEST_FILE_NAME;

const MAIN_CPP: &str = r#"#include <iostream>

int main() {
    std::cout << "Hello, C++!\n";
}
"#;

/// Creates a template in a new directory and returns its relative path.
///
/// Returns an error if that directory already exists.
pub fn create_project(name: &OsStr) -> Result<PathBuf, ProjectError> {
    let name = super::package_name(name)?;
    let root = PathBuf::from(name);
    create_directory(&root)?;

    if let Err(error) = initialize_template(&root, name) {
        let _ = fs::remove_dir(&root);
        return Err(error);
    }

    Ok(root)
}

/// Initializes a template in the current directory, preserving existing files.
///
/// Uses the directory name when no package name is supplied.
pub fn init_project(name: Option<&OsStr>) -> Result<PathBuf, ProjectError> {
    let root = env::current_dir().map_err(ProjectError::CurrentDirectory)?;
    let name = super::package_name(name.or_else(|| root.file_name()).unwrap_or_default())?;
    initialize_template(&root, name)?;
    Ok(root)
}

fn initialize_template(root: &Path, name: &str) -> Result<(), ProjectError> {
    let manifest_path = root.join(MANIFEST_FILE_NAME);
    // Reserve the manifest before touching the template so two initializers cannot share a project.
    let mut manifest =
        File::create_new(&manifest_path).map_err(|source| create_error(&manifest_path, source))?;
    let src = root.join("src");
    let mut created_src = false;
    let mut created_files = Vec::new();

    let result = (|| {
        created_src = ensure_source_directory(&src)?;
        write_template(root, name, &mut created_files)?;
        manifest
            .write_all(manifest_contents(name).as_bytes())
            .map_err(|source| create_error(&manifest_path, source))
    })();

    if result.is_err() {
        for path in created_files.iter().rev() {
            let _ = fs::remove_file(path);
        }
        if created_src {
            let _ = fs::remove_dir(&src);
        }
        drop(manifest);
        let _ = fs::remove_file(&manifest_path);
    }

    result
}

fn ensure_source_directory(path: &Path) -> Result<bool, ProjectError> {
    match fs::create_dir(path) {
        Ok(()) => Ok(true),
        Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {
            let metadata = fs::symlink_metadata(path).map_err(|error| create_error(path, error))?;
            if metadata.is_dir() {
                Ok(false)
            } else {
                Err(ProjectError::Conflict {
                    path: path.to_owned(),
                    expected: "a directory",
                })
            }
        }
        Err(source) => Err(create_error(path, source)),
    }
}

fn write_template(
    root: &Path,
    name: &str,
    created_files: &mut Vec<PathBuf>,
) -> Result<(), ProjectError> {
    let cmake = format!(
        r#"cmake_minimum_required(VERSION 3.20)
project({name} LANGUAGES CXX)

add_executable(app src/main.cpp)
target_compile_features(app PRIVATE cxx_std_20)
set_target_properties(app PROPERTIES CXX_EXTENSIONS OFF)

enable_testing()
add_test(NAME app_starts COMMAND app)
"#
    );

    for (relative_path, contents) in [
        ("src/main.cpp", MAIN_CPP),
        ("CMakeLists.txt", cmake.as_str()),
    ] {
        let path = root.join(relative_path);
        match File::create_new(&path) {
            Ok(mut file) => {
                created_files.push(path.clone());
                file.write_all(contents.as_bytes())
                    .map_err(|source| create_error(&path, source))?;
            }
            Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {
                let metadata =
                    fs::symlink_metadata(&path).map_err(|error| create_error(&path, error))?;
                if !metadata.is_file() {
                    return Err(ProjectError::Conflict {
                        path,
                        expected: "a regular file",
                    });
                }
            }
            Err(source) => return Err(create_error(&path, source)),
        }
    }
    Ok(())
}

fn manifest_contents(name: &str) -> String {
    format!(
        r#"schema-version = 1

[package]
name = "{name}"
version = "0.1.0"

[build]
kind = "executable"
cpp-standard = 20
"#
    )
}

fn create_directory(path: &Path) -> Result<(), ProjectError> {
    fs::create_dir(path).map_err(|source| create_error(path, source))
}

fn create_error(path: &Path, source: io::Error) -> ProjectError {
    ProjectError::Create {
        path: path.to_owned(),
        source,
    }
}

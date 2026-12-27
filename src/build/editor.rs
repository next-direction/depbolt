//! Explicit, read-only editor inputs. Never execute commands from a compilation database.
use std::fs;
use std::io;
use std::path::Path;

use serde_json::Value;

use super::cmake::BuildInputs;

pub(super) fn export(
    root: &Path,
    profile: &Path,
    inputs: &BuildInputs,
    builds: &[&Path],
) -> io::Result<()> {
    let output = profile.join("editor");
    let staging = tempfile::tempdir_in(profile)?;
    let next = staging.path().join("next");
    fs::create_dir(&next)?;
    let mut mappings = Vec::new();

    for (index, source) in inputs
        .includes
        .iter()
        .cloned()
        .chain(
            inputs
                .libraries
                .iter()
                .map(|library| library.prefix.join("include")),
        )
        .enumerate()
    {
        // Live include directories already survive cleanup. A header-only
        // project may even expose its root, which contains our staging tree.
        if !source.starts_with(profile) || next.starts_with(&source) || !source.try_exists()? {
            continue;
        }

        if source.canonicalize()? != source {
            return Err(io::Error::other("expected real editor include directory"));
        }

        let name = format!("include-{index}");
        super::cache::copy_tree(&source, &next.join(&name), &name)?;
        mappings.push((source, output.join(name)));
    }

    mappings.sort_by_key(|(source, _)| std::cmp::Reverse(source.as_os_str().len()));
    let mut entries = Vec::new();

    for build in builds {
        let path = build.join("compile_commands.json");

        if !path.try_exists()? {
            continue;
        }

        if path.canonicalize()? != path || !path.symlink_metadata()?.is_file() {
            return Err(io::Error::other("invalid compilation database path"));
        }

        let database: Vec<Value> = serde_json::from_slice(&fs::read(path)?)?;

        for mut entry in database {
            let Some(file) = entry["file"].as_str().map(Path::new) else {
                return Err(io::Error::other("missing compilation source"));
            };

            if !file.starts_with(root.join("src")) && !file.starts_with(root.join("tests")) {
                continue;
            }

            let mut command = entry["command"]
                .as_str()
                .ok_or_else(|| io::Error::other("missing compiler command"))?
                .to_owned();

            for (source, destination) in &mappings {
                command =
                    command.replace(&*source.to_string_lossy(), &destination.to_string_lossy());
            }

            entry["directory"] = serde_json::to_value(root)?;
            entry["command"] = Value::String(command);
            entries.push(entry);
        }
    }

    fs::write(
        next.join("compile_commands.json"),
        serde_json::to_vec_pretty(&entries)?,
    )?;

    if output.try_exists()? {
        super::ensure_directory(&output)?;
        fs::rename(&output, staging.path().join("old"))?;
    }

    fs::rename(next, &output)?;
    println!(
        "Exported {}",
        output.join("compile_commands.json").display()
    );
    Ok(())
}

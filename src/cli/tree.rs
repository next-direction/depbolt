use std::collections::BTreeSet;
use std::env;
use std::io::{self, Write};

use crate::project;
use crate::sources::PackageSource;

pub(super) fn run() -> io::Result<()> {
    let project = project::find_project(&env::current_dir()?).map_err(io::Error::other)?;
    let lockfile = project.checked_lockfile().map_err(io::Error::other)?;
    let manifest = &project.manifest;
    let mut output = io::stdout().lock();
    writeln!(output, "{} v{}", manifest.name, manifest.version)?;

    let Some(lockfile) = lockfile else {
        return Ok(());
    };

    // Push siblings in reverse name order so the smallest is visited first.
    let mut pending: Vec<_> = manifest
        .dependencies
        .keys()
        .rev()
        .map(|name| (name, 1))
        .collect();
    let mut seen = BTreeSet::new();

    while let Some((name, depth)) = pending.pop() {
        let package = &lockfile.packages()[name];
        write!(output, "{:width$}{name}", "", width = depth * 2)?;

        if let Some(pin) = &package.registry {
            write!(output, " v{}", pin.version)?;
        } else {
            match &package.source {
                PackageSource::Zot { .. } => unreachable!("Zot packages have a registry pin"),
                PackageSource::Git { commit, .. } => write!(output, " (git {commit})")?,
                PackageSource::Path(path) => write!(output, " (path {})", path.escape_debug())?,
            }
        }

        if depth == 1 && manifest.dev_dependencies.contains_key(name) {
            write!(output, " [dev]")?;
        }

        if !seen.insert(name) {
            writeln!(output, " (*)")?;
            continue;
        }

        writeln!(output)?;
        pending.extend(
            package
                .dependencies
                .iter()
                .rev()
                .map(|child| (child, depth + 1)),
        );
    }

    Ok(())
}

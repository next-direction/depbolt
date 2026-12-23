use std::ffi::OsString;
use std::io;
use std::num::NonZeroUsize;

use super::CliError;
use crate::registry::{self, ZotClient, index::Status};

pub(super) fn run(command: &str, args: impl Iterator<Item = OsString>) -> Result<(), CliError> {
    let invalid = CliError::InvalidRegistryArguments;
    let args = args
        .map(OsString::into_string)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| CliError::InvalidRegistryArguments)?;

    if command == "trust" {
        let words = args.iter().map(String::as_str).collect::<Vec<_>>();

        if !matches!(
            words.as_slice(),
            ["keys"]
                | ["init", _]
                | ["init", _, "--registry", _]
                | ["update" | "status"]
                | ["update" | "status", "--registry", _]
        ) {
            return Err(invalid);
        }

        return registry::trust::command(&args).map_err(CliError::Registry);
    }

    if matches!(command, "publish" | "login" | "logout") {
        return super::credentials::run(command, &args);
    }

    let (query, url) = match args.as_slice() {
        [query] => (query, registry::DEFAULT_REGISTRY),
        [query, flag, url] if flag == "--registry" => (query, url.as_str()),
        _ => return Err(invalid),
    };

    if query.trim().is_empty() || query.starts_with("--") {
        return Err(invalid);
    }

    let client = ZotClient::new(url).map_err(CliError::Registry)?;
    let page = NonZeroUsize::new(100).expect("positive page size");

    if command == "search" {
        for hit in client.search(query, page).map_err(CliError::Registry)? {
            println!("{} {}  {}", hit.name, hit.version, hit.description);
        }

        return Ok(());
    }

    let name = query.parse().map_err(|_| invalid)?;
    let index = client
        .package_index(&name, page)
        .map_err(CliError::Registry)?;

    if index.statuses().next().is_none() {
        return Err(CliError::Registry(io::Error::other(format!(
            "no releases for {name}"
        ))));
    }

    println!("{name} ({url})");

    for (version, status) in index.statuses().rev() {
        let label = match status {
            Status::Available => "available",
            Status::Yanked => "yanked",
            Status::Untrusted => "untrusted",
            Status::Conflict => "conflict",
        };

        if status == Status::Available {
            println!("{version} {label} (signature verified)");
        } else {
            println!("{version} {label}");
        }
    }

    if let Some((version, release)) = index.available().next_back() {
        println!("{version}  {}", release.metadata.description);
        println!("License: {}", release.metadata.license);

        if let Some(repository) = &release.metadata.repository {
            println!("Repository: {repository}");
        }

        if let Some(homepage) = &release.metadata.homepage {
            println!("Homepage: {homepage}");
        }

        println!("Manifest: {}", release.manifest_digest);
        println!("Archive: {}", release.archive_digest);
    }

    Ok(())
}

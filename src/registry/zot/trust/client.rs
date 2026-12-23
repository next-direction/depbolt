use std::env;
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use super::super::{ZotClient, cache};
use super::{Bundle, invalid};
use crate::registry::{self, trust};

pub(crate) fn command(args: &[String]) -> io::Result<()> {
    let args = args.iter().map(String::as_str).collect::<Vec<_>>();
    if args == ["keys"] {
        for key in super::super::signature::identities()?.keys() {
            println!("{key}");
        }

        return Ok(());
    }

    let (args, url) = match args.as_slice() {
        [rest @ .., "--registry", url] => (rest, *url),
        args => (args, registry::DEFAULT_REGISTRY),
    };
    registry::registry_url(url)?;
    let dir = directory(url)?;
    let _guard = trust::lock(&dir)?;
    let root = dir.join("root.json");

    if let ["init", file] = args {
        let roots: Vec<String> = serde_json::from_slice(&trust::read(Path::new(file))?)?;
        let doc = trust::root_chain(&roots, url)?;

        if doc.expires.as_second() <= trust::now() {
            return Err(invalid("expired trust anchor"));
        }

        let anchor = roots.last().expect("validated nonempty chain");
        File::create_new(root)?.write_all(anchor.as_bytes())?;
        println!(
            "Pinned {url} root {} {}",
            doc.version,
            trust::digest(anchor.as_bytes())
        );
        return Ok(());
    }

    let online = match args {
        ["update"] => true,
        ["status"] => false,
        _ => {
            return Err(invalid(
                "expected trust init <roots> | update | status [--registry <url>]",
            ));
        }
    };
    let result = load(url, online, &dir)?;
    println!(
        "Verified {url} snapshot {} until {}, {} packages",
        result.version,
        jiff::Timestamp::from_second(result.expires).map_err(invalid)?,
        result.observations.seen.len()
    );

    for publisher in result.policy.publishers {
        println!(
            "{} {} {:?}",
            publisher.vendor, publisher.key, publisher.status
        );
    }

    Ok(())
}

fn directory(url: &str) -> io::Result<PathBuf> {
    let base = env::var_os("XDG_STATE_HOME")
        .filter(|p| Path::new(p).is_absolute())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME")
                .filter(|p| Path::new(p).is_absolute())
                .map(|p| PathBuf::from(p).join(".local/state"))
        })
        .ok_or_else(|| invalid("missing trust state directory"))?;
    let dir = cache::directory(&base.join("depbolt/trust"), url);
    Ok(dir)
}

pub(in crate::registry::zot) fn refresh(url: &str, online: bool) -> io::Result<super::Verified> {
    let dir = directory(url)?;
    let _guard = trust::lock(&dir)?;
    load(url, online, &dir)
}

fn anchor(url: &str, dir: &Path) -> io::Result<String> {
    let root = dir.join("root.json");

    // An explicit pin takes precedence, even if it is unreadable or a broken symlink.
    if url == registry::CENTRAL
        && let Err(error) = root.symlink_metadata()
        && error.kind() == io::ErrorKind::NotFound
    {
        return Ok(include_str!("central-root.json").trim_end().to_owned());
    }

    std::fs::read_to_string(root)
        .map_err(|e| invalid(format!("trust anchor unavailable for {url}: {e}")))
}

fn load(url: &str, online: bool, dir: &Path) -> io::Result<super::Verified> {
    let anchor = anchor(url, dir)?;
    let state = dir.join("current.json");
    let previous: Option<Bundle> = match trust::read(&state) {
        Ok(bytes) => Some(serde_json::from_slice(&bytes)?),
        Err(e) if online && e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => {
            return Err(invalid(format!(
                "trust state unavailable, run trust update: {e}"
            )));
        }
    };
    let result = if online {
        let bytes = ZotClient::new(url)?.trust_bytes()?;
        let bundle: Bundle = serde_json::from_slice(&bytes)?;
        let result = bundle.verify(url, &anchor, previous.as_ref())?;
        trust::save(&state, &bytes)?;
        result
    } else {
        previous
            .expect("local state required offline")
            .verify(url, &anchor, None)?
    };
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_root_matches_the_independently_verified_central_pin() {
        let dir = tempfile::tempdir().unwrap();
        let root = anchor(registry::CENTRAL, dir.path()).unwrap();
        assert_eq!(
            trust::digest(root.as_bytes()),
            "sha256:9aae1d995682ed5da10ca20126ca3d9a9f0e929a1c1d9d7ce466da2e883e8e5b"
        );
        let doc = trust::root_chain(&[root], registry::CENTRAL).unwrap();
        assert_eq!(doc.version.get(), 1);
        assert!(anchor("https://registry.depbolt.dev/other", dir.path()).is_err());
        assert!(anchor("https://other.example.org/depbolt", dir.path()).is_err());
        assert_eq!(
            anchor(registry::DEFAULT_REGISTRY, dir.path()).is_ok(),
            registry::DEFAULT_REGISTRY == registry::CENTRAL,
            "a custom default must never inherit the central trust anchor"
        );
        assert!(load(registry::CENTRAL, false, dir.path()).is_err());
    }

    #[test]
    fn explicit_pin_is_never_silently_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("root.json");
        std::os::unix::fs::symlink("missing", &file).unwrap();
        assert!(anchor(registry::CENTRAL, dir.path()).is_err());
        std::fs::write(dir.path().join("missing"), "explicit pin").unwrap();
        assert_eq!(
            anchor(registry::CENTRAL, dir.path()).unwrap(),
            "explicit pin"
        );
    }
}

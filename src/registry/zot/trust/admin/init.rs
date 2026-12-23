use std::collections::HashSet;
use std::fs::DirBuilder;
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};

use super::{invalid, trust};

pub(super) const HELP: &str = "depbolt-trust init <root|admin|worker> <dir>
Use a separate protected directory on each role's trusted machine.
A new directory generates unencrypted keys. An existing directory is verified only.
root    Keep root.key offline and back it up separately.
admin   Authorize publishers with targets.key.
worker  Prepare snapshot, timestamp and observer keys on the worker host.";

pub(super) fn prepare(role: &str, dir: &Path) -> io::Result<()> {
    let (names, next): (&[&str], _) = match role {
        "root" => (
            &["root"],
            "Keep root.key offline. Verify targets.pub, snapshot.pub and timestamp.pub before signing.",
        ),
        "admin" => (
            &["targets"],
            "Send targets.pub to the root owner. Keep targets.key on the admin machine.",
        ),
        "worker" => (
            &["snapshot", "timestamp", "observer"],
            "Send snapshot.pub and timestamp.pub to the root owner and observer.pub to the admin.",
        ),
        _ => return Err(invalid(HELP)),
    };

    let normalized = dir.components().collect::<PathBuf>();
    let dir = normalized.as_path();

    let action = match DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {
            for name in names {
                let stem = dir.join(name);
                super::generate(stem.to_str().ok_or_else(|| invalid("invalid key path"))?)?;
            }

            "Created and verified"
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => "Verified existing",
        Err(error) => return Err(error),
    };

    let metadata = dir.symlink_metadata()?;

    if !metadata.is_dir() || metadata.permissions().mode() & 0o077 != 0 {
        return Err(invalid("expected a private role directory (0700)"));
    }

    let mut keys = HashSet::new();

    for name in names {
        let public = verify_pair(dir, name)
            .map_err(|error| invalid(format!("cannot verify {name} pair: {error}")))?;

        if !keys.insert(public) {
            return Err(invalid("worker roles require distinct keys"));
        }
    }

    println!("{action} {role} keys. {next}");
    Ok(())
}

fn verify_pair(dir: &Path, name: &str) -> io::Result<Vec<u8>> {
    let private = dir.join(format!("{name}.key"));
    let public = dir.join(format!("{name}.pub"));
    let metadata = private.symlink_metadata()?;

    if !metadata.is_file()
        || metadata.permissions().mode() & 0o077 != 0
        || !public.symlink_metadata()?.is_file()
    {
        return Err(invalid("expected regular files and a private key (0600)"));
    }

    let pair = Ed25519KeyPair::from_pkcs8(&trust::read(&private)?).map_err(invalid)?;
    let expected = format!("{}\n", hex::encode(pair.public_key().as_ref()));
    let bytes = trust::read(&public)?;

    if bytes != expected.as_bytes() {
        return Err(invalid("public key does not match private key"));
    }

    Ok(bytes)
}

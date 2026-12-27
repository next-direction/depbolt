use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::cmake::BuildInputs;
use super::toolchain::Toolchain;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Isolation {
    #[default]
    Host,
    Bubblewrap,
}

const BWRAP: &str = "/usr/bin/bwrap";

impl Isolation {
    pub(super) fn check(self, tools: &Toolchain) -> io::Result<()> {
        if self == Self::Host {
            eprintln!(
                "Build runs without isolation; only build trusted project and package sources."
            );
            return Ok(());
        }

        if !Path::new(BWRAP).is_file() {
            return Err(io::Error::other(
                "Zot builds require /usr/bin/bwrap (Debian/Ubuntu: sudo apt install bubblewrap)",
            ));
        }

        for tool in tools.tools() {
            if !tool.path.canonicalize()?.starts_with("/usr") {
                return Err(io::Error::other(format!(
                    "Zot builds require system tools under /usr; check PATH for {}",
                    tool.path.display()
                )));
            }
        }

        eprintln!(
            "Bubblewrap isolation for Zot build and tests; no external network. Verified local artifact reuse enabled for eligible Zot packages."
        );
        Ok(())
    }
}

/// One process boundary per step. Only the current build tree survives writable.
pub(super) struct Sandbox<'a> {
    inputs: &'a BuildInputs,
    sources: Vec<PathBuf>,
    output: &'a Path,
}

impl<'a> Sandbox<'a> {
    pub(super) fn new(inputs: &'a BuildInputs, output: &'a Path, source: &Path) -> Self {
        Self {
            inputs,
            sources: vec![source.to_owned()],
            output,
        }
    }

    pub(super) fn add_source(&mut self, path: PathBuf) {
        self.sources.push(path);
    }

    pub(super) fn application(
        inputs: &'a BuildInputs,
        work: &'a Path,
        configuration: &Path,
        root: &Path,
        purpose: super::BuildPurpose,
    ) -> io::Result<Self> {
        let mut sandbox = Self::new(inputs, work, configuration);

        if inputs.isolation == Isolation::Bubblewrap {
            sandbox.sources.push(root.join("src"));

            for directory in ["include", "tests"] {
                let path = root.join(directory);

                if (directory != "tests" || purpose == super::BuildPurpose::Test)
                    && path.try_exists()?
                {
                    sandbox.sources.push(path);
                }
            }
        }

        Ok(sandbox)
    }

    pub(super) fn wrap(&self, command: &mut Command) -> io::Result<()> {
        if self.inputs.isolation == Isolation::Host {
            return Ok(());
        }

        let mut isolated = Command::new(BWRAP);
        isolated.env_clear().args([
            "--unshare-all",
            "--unshare-user",
            "--disable-userns",
            "--die-with-parent",
            "--new-session",
            "--cap-drop",
            "ALL",
            "--ro-bind",
            "/usr",
            "/usr",
            "--symlink",
            "usr/bin",
            "/bin",
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/lib64",
            "/lib64",
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "--tmpfs",
            "/tmp",
            "--dir",
            "/tmp/home",
            "--setenv",
            "HOME",
            "/tmp/home",
            "--setenv",
            "PATH",
            "/usr/bin",
            "--setenv",
            "LC_ALL",
            "C",
        ]);

        for path in self
            .sources
            .iter()
            .chain(&self.inputs.includes)
            .chain(self.inputs.libraries.iter().map(|library| &library.prefix))
        {
            // A package must never redirect a host-side bind through a symlink.
            if !path.is_dir() || path.canonicalize()? != *path {
                return Err(io::Error::other(format!(
                    "expected an absolute sandbox input directory without symlinks: {}",
                    path.display()
                )));
            }

            isolated.arg("--ro-bind").arg(path).arg(path);
        }

        isolated
            .arg("--bind")
            .arg(self.output)
            .arg(self.output)
            .arg("--chdir")
            .arg(self.output);

        for (key, value) in command.get_envs() {
            if let Some(value) = value {
                isolated.arg("--setenv").arg(key).arg(value);
            }
        }

        isolated
            .arg("--")
            .arg(command.get_program())
            .args(command.get_args());
        *command = isolated;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn rejects_redirected_installation_before_binding_host_paths() {
        let root = tempfile::tempdir().unwrap();
        let prefix = root.path().join("install");
        symlink(root.path(), &prefix).unwrap();
        let inputs = BuildInputs {
            isolation: Isolation::Bubblewrap,
            includes: vec![prefix],
            ..Default::default()
        };
        let sandbox = Sandbox::new(&inputs, root.path(), root.path());
        let error = sandbox.wrap(&mut Command::new("cmake")).unwrap_err();
        assert!(error.to_string().contains("without symlinks"));
    }
}

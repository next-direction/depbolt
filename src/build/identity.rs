use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use sha2::{Digest, Sha256};

mod compatibility;

use super::sandbox::Isolation;
use super::sources::PreparedPackage;
use super::toolchain::Toolchain;
use crate::manifest::BuildKind;
use crate::project::Project;
use crate::project::profile::Profile;

#[derive(Clone, Default)]
pub(super) struct Fingerprint {
    hash: Sha256,
    uncertain: bool,
}

impl Fingerprint {
    // Length prefixes distinguish e.g. ["ab", "c"] from ["a", "bc"].
    pub(super) fn field(&mut self, name: &str, value: impl AsRef<[u8]>) {
        for bytes in [name.as_bytes(), value.as_ref()] {
            self.hash.update((bytes.len() as u64).to_le_bytes());
            self.hash.update(bytes);
        }
    }

    pub(super) fn finish(self) -> String {
        format!("{:x}", self.hash.finalize())
    }

    fn recipe(&mut self, name: &str, kind: &BuildKind) {
        self.field("package", name);

        match kind {
            BuildKind::Executable { target } => self.field("executable", target),
            BuildKind::Library { .. } => self.field("generated-library", "1"),
            BuildKind::HeaderOnly { include_dir } => self.field("headers", include_dir),
            BuildKind::CmakeInterface {
                cmake_package,
                target,
                cmake_options,
            }
            | BuildKind::CmakeLibrary {
                cmake_package,
                target,
                cmake_options,
                ..
            } => {
                if matches!(kind, BuildKind::CmakeInterface { .. }) {
                    self.field("interface", cmake_package);
                } else {
                    self.field("cmake", cmake_package);
                }

                self.field("target", target);

                for (key, enabled) in cmake_options {
                    self.field("option", key);
                    self.field("enabled", [u8::from(*enabled)]);
                }
            }
        }
    }

    fn tree(
        &mut self,
        root: &Path,
        relative: &Path,
        excluded: &BTreeSet<String>,
    ) -> io::Result<()> {
        let path = root.join(relative);
        let metadata = fs::symlink_metadata(&path)?;

        if metadata.is_dir() {
            let entries = fs::read_dir(&path)?
                .map(|entry| entry.map(|e| e.file_name()))
                .collect::<io::Result<BTreeSet<_>>>()?;

            for entry in entries {
                if relative.as_os_str().is_empty()
                    && matches!(entry.to_str(), Some(".git" | ".depbolt" | "build"))
                {
                    continue;
                }

                let child = relative.join(entry);

                if !child.to_str().is_some_and(|s| excluded.contains(s)) {
                    self.tree(root, &child, excluded)?;
                }
            }
        } else if metadata.is_file() {
            self.field("mode", metadata.mode().to_le_bytes());
            self.field("file", relative.as_os_str().as_encoded_bytes());
            let mut digest = Sha256::new();
            io::copy(&mut fs::File::open(path)?, &mut digest)?;
            self.field("content", digest.finalize());
        } else if metadata.is_symlink() {
            self.uncertain = true;
            self.field("link", relative.as_os_str().as_encoded_bytes());
            self.field(
                "destination",
                fs::read_link(path)?.as_os_str().as_encoded_bytes(),
            );
        } else {
            return Err(io::Error::other(format!(
                "unsupported source {}",
                path.display()
            )));
        }

        Ok(())
    }
}

fn unknown_flag(flag: &str) -> bool {
    if crate::project::profile::warning_flag(flag)
        || matches!(
            flag,
            "-fno-sanitize-recover=all" | "-fno-omit-frame-pointer"
        )
    {
        return false;
    }
    !["-D", "-U", "-O", "-g", "-std=", "-fsanitize="]
        .iter()
        .any(|prefix| flag.starts_with(prefix))
}

fn unsupported_flags<'a>(source: &str, flags: impl Iterator<Item = &'a str>) -> bool {
    let mut unsupported = false;
    for (index, flag) in flags.enumerate() {
        if unknown_flag(flag) {
            // Only report known option families. Paths, values and arbitrary tokens can be sensitive.
            let family = [
                "-I",
                "-L",
                "-Wl,",
                "-isystem",
                "-include",
                "-fplugin=",
                "-march=",
                "-W",
                "@",
            ]
            .into_iter()
            .find(|prefix| flag.starts_with(prefix))
            .unwrap_or("unrecognized");
            eprintln!(
                "Cache bypass: unsupported flag in {source}[{index}] ({family}, argument hidden)"
            );
            unsupported = true;
        }
    }
    unsupported
}

// Prefix hashes keep the cache key unchanged. Only the first differing
// checkpoint is meaningful because each later hash includes its predecessors.
pub(super) struct Comparison {
    checkpoints: Vec<(&'static str, String)>,
}

impl Comparison {
    fn mark(&mut self, group: &'static str, id: &Fingerprint) {
        self.checkpoints.push((group, id.clone().finish()));
    }

    pub fn explain(&self, path: &Path) -> &'static str {
        let Ok(previous) = fs::symlink_metadata(path).and_then(|meta| {
            if meta.is_file() && meta.len() < 1024 {
                fs::read_to_string(path)
            } else {
                Err(io::Error::other("invalid comparison file"))
            }
        }) else {
            return "no previous local comparison";
        };
        let mut lines = previous.lines();

        for (group, digest) in &self.checkpoints {
            if lines.next() != Some(digest.as_str()) {
                return group;
            }
        }

        "same inputs, artifact unavailable"
    }

    pub fn save(&self, path: &Path) {
        let contents = self
            .checkpoints
            .iter()
            .map(|(_, hash)| hash.as_str())
            .collect::<Vec<_>>()
            .join("\n");

        if let Err(error) = super::cmake::write_configuration(path, &contents) {
            eprintln!("Cannot save cache comparison {}: {error}", path.display());
        }
    }
}

pub(super) struct Identities {
    project_warnings: Vec<String>,
    comparison: Comparison,
    common: Fingerprint,
    bypass: BTreeSet<String>,
    packages: BTreeMap<String, String>,
    portable: Option<Fingerprint>,
    variants: BTreeMap<String, String>,
}

impl Identities {
    pub fn new(toolchain: &Toolchain, name: &str, profile: &Profile, isolation: Isolation) -> Self {
        let mut common = Fingerprint::default();
        common.field("recipe", "depbolt-v3-c++20");
        if isolation == Isolation::Bubblewrap {
            common.field("isolation", "bubblewrap-v1");
        }

        common.field("os", env::consts::OS);
        common.field("arch", env::consts::ARCH);
        common.field("compiler", format!("{:?}", toolchain.family));

        for tool in toolchain.tools() {
            common.field("path", tool.path.as_os_str().as_encoded_bytes());
            common.field("version", tool.version.to_string());
        }

        common.field("stdlib", &toolchain.standard_library);
        let mut comparison = Comparison {
            checkpoints: Vec::new(),
        };
        comparison.mark("toolchain or platform changed", &common);
        common.field("profile", name);
        common.field("configuration", profile.cmake_name);

        for flag in &profile.cxxflags {
            common.field("cxxflag", flag);
        }

        for flag in &profile.ldflags {
            common.field("ldflag", flag);
        }

        comparison.mark("profile or flags changed", &common);

        match fs::read("/var/lib/dpkg/status") {
            Ok(status) => common.field("dpkg", status),
            Err(_) => common.uncertain = true,
        }

        for tool in toolchain.tools() {
            if let Ok(meta) = fs::metadata(&tool.path) {
                common.field("inode", meta.ino().to_le_bytes());
                common.field("ctime", meta.ctime().to_le_bytes());
                common.field("nanos", meta.ctime_nsec().to_le_bytes());
            } else {
                common.uncertain = true;
            }
        }

        comparison.mark("system packages or tool files changed", &common);

        for (key, value) in env::vars_os().collect::<BTreeMap<_, _>>() {
            let name = key.to_str().unwrap_or_default();

            if matches!(
                name,
                "PWD" | "OLDPWD" | "SHLVL" | "_" | "TERM" | "XDG_CACHE_HOME"
            ) {
                continue;
            }

            common.field("env-name", key.as_encoded_bytes());
            common.field("env-value", value.as_encoded_bytes());

            if matches!(
                name,
                "CPATH"
                    | "CPLUS_INCLUDE_PATH"
                    | "C_INCLUDE_PATH"
                    | "LIBRARY_PATH"
                    | "LD_LIBRARY_PATH"
                    | "LD_PRELOAD"
                    | "CMAKE_PREFIX_PATH"
                    | "CMAKE_TOOLCHAIN_FILE"
                    | "PKG_CONFIG_PATH"
                    | "GCC_EXEC_PREFIX"
                    | "COMPILER_PATH"
                    | "CMAKE_PROJECT_INCLUDE"
            ) || (matches!(name, "CXXFLAGS" | "LDFLAGS" | "CFLAGS")
                && unsupported_flags(name, value.to_string_lossy().split_whitespace()))
            {
                common.uncertain = true;
            }
        }

        for (field, flags) in [
            ("cxxflags", &profile.cxxflags),
            ("ldflags", &profile.ldflags),
        ] {
            common.uncertain |= unsupported_flags(
                &format!("profile.{name}.{field}"),
                flags.iter().map(String::as_str),
            );
        }

        comparison.mark("build environment changed", &common);

        Self {
            project_warnings: profile.project_warnings.clone(),
            comparison,
            common,
            bypass: BTreeSet::new(),
            packages: BTreeMap::new(),
            portable: match isolation {
                Isolation::Bubblewrap => compatibility::profile(toolchain, profile),
                Isolation::Host => None,
            },
            variants: BTreeMap::new(),
        }
    }

    fn variant<'a>(
        common: &Fingerprint,
        packages: &BTreeMap<String, String>,
        name: &str,
        kind: &BuildKind,
        children: impl Iterator<Item = &'a String>,
    ) -> Fingerprint {
        let mut id = common.clone();
        id.recipe(name, kind);

        for child in children.collect::<BTreeSet<_>>() {
            id.field("dependency", child);
            id.field("id", &packages[child]);
        }

        id
    }

    fn options(id: &mut Fingerprint, package: &PreparedPackage) {
        id.field("linkage", package.linkage.to_string());

        for feature in &package.features {
            id.field("feature", feature);
        }
    }

    pub fn package(
        &mut self,
        name: &str,
        package: &PreparedPackage,
        kind: &BuildKind,
    ) -> io::Result<Comparison> {
        let mut comparison = Comparison {
            checkpoints: self.comparison.checkpoints.clone(),
        };
        comparison.mark(
            "adapter or CMake options changed",
            &Self::variant(&self.common, &self.packages, name, kind, std::iter::empty()),
        );
        let mut id = Self::variant(
            &self.common,
            &self.packages,
            name,
            kind,
            package.dependencies.iter(),
        );
        comparison.mark("dependencies changed", &id);
        Self::options(&mut id, package);

        comparison.mark("linkage or features changed", &id);

        if let crate::project::PackageSource::Zot {
            repository,
            manifest_digest,
            archive_digest,
        } = &package.source
        {
            let source = |key: &mut Fingerprint| {
                key.field("repository", repository);
                key.field("manifest", manifest_digest);
                key.field("archive", archive_digest);
            };
            source(&mut id);

            if let Some(base) = &self.portable
                && package
                    .dependencies
                    .iter()
                    .all(|dep| self.variants.contains_key(dep))
            {
                let mut key = Self::variant(
                    base,
                    &self.variants,
                    name,
                    kind,
                    package.dependencies.iter(),
                );
                Self::options(&mut key, package);
                source(&mut key);
                self.variants.insert(name.to_owned(), key.finish());
            }
        } else if let Some(commit) = package.source.commit() {
            id.field("location", package.source.location());
            id.field("commit", commit);
        } else {
            id.field(
                "directory",
                package
                    .directory
                    .canonicalize()?
                    .as_os_str()
                    .as_encoded_bytes(),
            );
            id.tree(&package.directory, Path::new(""), &BTreeSet::new())?;
        }

        if id.uncertain
            || package
                .dependencies
                .iter()
                .any(|dep| self.bypass.contains(dep))
        {
            self.bypass.insert(name.to_owned());
        }

        comparison.mark("package sources changed", &id);
        self.packages.insert(name.to_owned(), id.finish());
        Ok(comparison)
    }

    pub fn cache_key(&self, name: &str) -> Option<&str> {
        (!self.bypass.contains(name)).then(|| self.packages[name].as_str())
    }

    pub fn bypass(&mut self, name: &str) {
        self.bypass.insert(name.to_owned());
    }

    pub fn application(&self, project: &Project) -> io::Result<String> {
        let manifest = &project.manifest;
        let mut id = Self::variant(
            &self.common,
            &self.packages,
            &manifest.name,
            &manifest.build,
            manifest.dependencies.keys(),
        );
        for flag in &self.project_warnings {
            id.field("project-warning", flag);
        }
        id.field("version", manifest.version.to_string());
        id.tree(&project.root, Path::new("src"), &manifest.sources.excluded)?;

        if project.root.join("include").try_exists()? {
            id.tree(&project.root, Path::new("include"), &BTreeSet::new())?;
        }

        Ok(id.finish())
    }

    pub fn report(&self, name: &str, id: &str) {
        for (package, digest) in &self.packages {
            eprintln!("Build ID {package}: {digest}");
        }

        eprintln!("Build ID {name}: {id}");

        for (package, digest) in &self.variants {
            eprintln!("Compatibility ID {package}: {digest}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::PackageSource;

    #[test]
    fn checked_flags_do_not_admit_untracked_inputs() {
        for flag in [
            "-Wall",
            "-Wextra",
            "-Wpedantic",
            "-Werror",
            "-Wconversion",
            "-Wshadow",
            "-fsanitize=address,undefined",
            "-fno-omit-frame-pointer",
            "-fno-sanitize-recover=all",
        ] {
            assert!(!unknown_flag(flag), "{flag}");
        }
        for flag in [
            "-Wl,@file",
            "-Wp,-include,file",
            "-Ipath",
            "-Wall @file",
            "-fno-sanitize-recover=other",
        ] {
            assert!(unknown_flag(flag), "{flag}");
        }
    }

    fn variants(source: PackageSource, local: &str) -> BTreeMap<String, String> {
        let mut common = Fingerprint::default();
        common.field("local", local);
        let mut ids = Identities {
            project_warnings: Vec::new(),
            comparison: Comparison {
                checkpoints: vec![],
            },
            common,
            bypass: BTreeSet::new(),
            packages: BTreeMap::new(),
            portable: Some(Fingerprint::default()),
            variants: BTreeMap::new(),
        };
        let mut package = PreparedPackage {
            linkage: Default::default(),
            features: BTreeSet::new(),
            feature_options: BTreeMap::new(),
            source,
            directory: local.into(),
            dependencies: vec![],
        };
        let kind = BuildKind::HeaderOnly {
            include_dir: "include".into(),
        };
        ids.package("vendor/child", &package, &kind).unwrap();
        package.dependencies.push("vendor/child".into());
        package.source = zot("parent");
        ids.package("vendor/parent", &package, &kind).unwrap();
        ids.variants
    }

    fn zot(digest: &str) -> PackageSource {
        PackageSource::Zot {
            repository: "https://example.org/repository".into(),
            manifest_digest: digest.into(),
            archive_digest: "archive".into(),
        }
    }

    #[test]
    fn variants_follow_dependencies_and_ignore_local_inputs() {
        let first = variants(zot("A"), "/first");
        assert_eq!(first, variants(zot("A"), "/second"));
        let changed = variants(zot("B"), "/first");
        assert_ne!(first["vendor/parent"], changed["vendor/parent"]);
        let git = PackageSource::Git {
            git: "https://example.org/source".into(),
            commit: "commit".into(),
        };
        assert!(variants(git, "/first").is_empty());
    }
}

#[cfg(test)]
mod binary_test;

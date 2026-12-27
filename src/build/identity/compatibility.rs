use std::path::Path;
use std::process::Command;

use super::Fingerprint;
use crate::build::toolchain::{Compiler, Toolchain};
use crate::project::profile::Profile;

fn probe(path: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new(path)
        .env_clear()
        .env("PATH", "/usr/bin")
        .env("LC_ALL", "C")
        .args(args)
        .output()
        .ok()?;

    if !output.status.success() || !output.stderr.is_empty() {
        return None;
    }

    let text = String::from_utf8(output.stdout).ok()?;
    (!text.trim().is_empty()).then(|| text.trim().to_owned())
}

// Never pass arbitrary project flags (plugins, response files, etc.) to a host probe.
fn supported(profile: &Profile) -> bool {
    profile.ldflags.is_empty()
        && matches!(profile.cmake_name, "Debug" | "Release")
        && match profile.cxxflags.as_slice() {
            [] => true,
            [flag] => matches!(
                flag.as_str(),
                "-D_GLIBCXX_USE_CXX11_ABI=0" | "-D_GLIBCXX_USE_CXX11_ABI=1"
            ),
            _ => false,
        }
}

fn definitions(id: &mut Fingerprint, language: &str, macros: &str) -> Option<()> {
    for name in ["__GLIBC__", "__GLIBC_MINOR__", "__x86_64__", "__LP64__"] {
        number(macros, name)?;
    }

    if language == "c++" {
        number(macros, "__GLIBCXX__")?;
        number(macros, "_GLIBCXX_RELEASE")?;

        if number(macros, "_GLIBCXX_USE_CXX11_ABI")? > 1 {
            return None;
        }
    }

    let mut lines: Vec<_> = macros.lines().collect();
    lines.sort_unstable();

    for line in lines {
        id.field(language, line);
    }

    Some(())
}

fn number(macros: &str, name: &str) -> Option<u32> {
    let prefix = format!("#define {name} ");
    macros
        .lines()
        .find_map(|line| line.strip_prefix(&prefix))?
        .parse()
        .ok()
}

// This identifies requested inputs only. It never grants permission to use a binary.
pub(super) fn profile(tools: &Toolchain, profile: &Profile) -> Option<Fingerprint> {
    if !supported(profile) {
        return None;
    }

    let mut id = Fingerprint::default();
    id.field("toolchain", "depbolt-linux-v1");
    id.field("recipe", "cmake-c++20-v1");
    id.field(
        "family",
        match tools.family {
            Compiler::Gcc => "gcc",
            Compiler::Clang => "clang",
        },
    );

    for tool in tools.tools() {
        id.field("version", tool.version.to_string());
    }

    let target = probe(&tools.compiler.path, &["-dumpmachine"])?;

    if !matches!(target.as_str(), "x86_64-linux-gnu" | "x86_64-pc-linux-gnu")
        || target != probe(&tools.c_compiler.path, &["-dumpmachine"])?
    {
        return None;
    }

    id.field("target", target);

    for tool in [&tools.compiler, &tools.c_compiler] {
        let linker = probe(&tool.path, &["-print-prog-name=ld"])?;

        if !matches!(linker.as_str(), "ld" | "/usr/bin/ld") {
            return None;
        }
    }

    let linker = probe(Path::new("/usr/bin/ld"), &["--version"])?;
    id.field("ld", linker.lines().next()?);
    let c = probe(
        &tools.c_compiler.path,
        &[
            "-dM",
            "-E",
            "-x",
            "c",
            "-include",
            "features.h",
            "/dev/null",
        ],
    )?;
    definitions(&mut id, "c", &c)?;
    let mut args = vec![
        "-std=c++20",
        "-dM",
        "-E",
        "-x",
        "c++",
        "-include",
        "version",
    ];
    args.extend(profile.cxxflags.iter().map(String::as_str));
    args.push("/dev/null");
    let cpp = probe(&tools.compiler.path, &args)?;
    definitions(&mut id, "c++", &cpp)?;
    id.field("configuration", profile.cmake_name);

    for flag in &profile.cxxflags {
        id.field("cxxflag", flag);
    }

    Some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_arbitrary_probe_inputs() {
        let mut profile = Profile {
            override_workspace: false,
            project_warnings: Vec::new(),
            cmake_name: "Release",
            cxxflags: Vec::new(),
            ldflags: Vec::new(),
        };
        assert!(supported(&profile));

        for flag in [
            "@file",
            "-march=native",
            "-D_GLIBCXX_USE_CXX11_ABI=1 -plugin",
        ] {
            profile.cxxflags = vec![flag.to_owned()];
            assert!(!supported(&profile));
        }

        profile.cxxflags.clear();
        profile.ldflags.push("-flto".to_owned());
        assert!(!supported(&profile));
    }

    #[test]
    fn macro_order_is_irrelevant_but_abi_is_required_and_distinct() {
        let macros = "#define __GLIBC__ 2\n#define __GLIBC_MINOR__ 39\n#define __LP64__ 1\n#define __x86_64__ 1\n#define __GLIBCXX__ 20240904\n#define _GLIBCXX_RELEASE 13";
        let abi = "#define _GLIBCXX_USE_CXX11_ABI";
        let digest = |text: &str| {
            let mut id = Fingerprint::default();
            definitions(&mut id, "c++", text)?;
            Some(id.finish())
        };
        assert_eq!(digest(macros), None);
        assert_eq!(digest(&format!("{macros}\n{abi} 2")), None);
        let old = digest(&format!("{macros}\n{abi} 0")).unwrap();
        let new = digest(&format!("{macros}\n{abi} 1")).unwrap();
        assert_ne!(old, new);
        assert_eq!(Some(new), digest(&format!("{abi} 1\n{macros}")));
    }

    #[test]
    #[ignore = "requires system GCC, Clang, GNU ld, glibc and libstdc++"]
    fn installed_profiles_distinguish_compilers_configuration_and_abi() {
        let gcc = Toolchain::detect().unwrap();
        let clang = Toolchain::detect_for(Compiler::Clang).unwrap();
        let mut settings = Profile {
            override_workspace: false,
            project_warnings: Vec::new(),
            cmake_name: "Debug",
            cxxflags: Vec::new(),
            ldflags: Vec::new(),
        };
        let key = |tools: &Toolchain, settings: &Profile| {
            profile(tools, settings)
                .expect("supported profile")
                .finish()
        };
        let debug = key(&gcc, &settings);
        assert_eq!(debug, key(&gcc, &settings));
        assert_ne!(debug, key(&clang, &settings));
        settings.cmake_name = "Release";
        assert_ne!(debug, key(&gcc, &settings));
        settings.cxxflags = vec!["-D_GLIBCXX_USE_CXX11_ABI=0".into()];
        let old = key(&gcc, &settings);
        settings.cxxflags = vec!["-D_GLIBCXX_USE_CXX11_ABI=1".into()];
        assert_ne!(old, key(&gcc, &settings));
        settings.cxxflags = vec!["-march=native".into()];
        assert!(profile(&gcc, &settings).is_none());
    }
}

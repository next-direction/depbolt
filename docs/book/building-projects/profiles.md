# Build Profiles

Debug is the default. Use `--release` or `--profile release` for a release build. To customize compiler or linker flags, add named profiles to `depbolt.toml` or share them through a [workspace](../advanced-usage/workspaces.md).

```toml
[profile.sanitize]
inherits = "debug"
cxxflags = ["-fsanitize=address", "-fno-omit-frame-pointer"]
ldflags = ["-fsanitize=address"]

[profile.small]
inherits = "release"
cxxflags = ["-Os"]
```

Each profile must inherit from `debug` or `release`. Both names are reserved. Each optional list contains one argument per string. Compiler flags affect translation of source files and linker flags affect the final link. Profiles apply to the application and its compiled dependencies.

```sh
depbolt run --profile sanitize
depbolt test --profile small --compiler clang
depbolt install --profile release --prefix ./dist
```

Select one profile per invocation. The sanitizer example requires the compiler's AddressSanitizer runtime. Review flags in unfamiliar projects and parent workspaces before running builds.

## Strict checks in your own code

To treat warnings as errors in your library and its tests while building Catch2 with the same sanitizers, use this profile in the project or workspace.

```toml
[profile.checked]
inherits = "debug"
project-warnings = ["-Wall", "-Wextra", "-Wpedantic", "-Werror", "-Wconversion", "-Wshadow"]
cxxflags = ["-fsanitize=address,undefined", "-fno-omit-frame-pointer", "-fno-sanitize-recover=all"]
ldflags = ["-fsanitize=address,undefined"]
```

With a locked project and reviewed dependencies, run `depbolt test --profile checked --locked --allow-package-builds`. Edit a test and repeat in the same shell. Look for `Cache hit depbolt/catch2`. The tests still run.

- `project-warnings` accepts any subset of the six options above, starting in 1.0.0-beta.3.1. Each directly selected project gets these warnings after its shared compiler flags. A sibling built as a dependency skips them. Its own test run applies its selected profile.
- `cxxflags` and `ldflags` still apply across the build. Move an existing `-Werror` out of `cxxflags` to limit it to your project. Warnings from included headers can still appear when compiling your sources.
- Changing only `project-warnings` leaves dependency cache keys intact. Changing shared flags, including sanitizer settings, changes those keys. Profiles leave the lockfile unchanged. See [Caching](../advanced-usage/caching.md) for diagnostics.

---

[Handbook](../README.md) · [Contents](../SUMMARY.md) · [Next · Toolchains](toolchains.md)

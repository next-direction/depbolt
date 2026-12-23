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

---

[Handbook](../README.md) · [Contents](../SUMMARY.md) · [Next · Toolchains](toolchains.md)

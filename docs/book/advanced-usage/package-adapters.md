# Package Adapters

For sources without a depbolt manifest, describe the exported build interface in the application's `depbolt.toml`. First add and resolve each source. The adapter name matches the direct dependency name.

## Compiled libraries

For the [fmt example](../dependencies/git.md), use just the first table. To build spdlog with external fmt, also add spdlog as a direct dependency, run `depbolt update` and include the second table.

```toml
[adapters.fmt]
kind = "cmake-library"
cpp-standard = 20
cmake-package = "fmt"
target = "fmt::fmt"
cmake-options = { FMT_TEST = false, FMT_DOC = false }

[adapters.spdlog]
kind = "cmake-library"
cpp-standard = 20
cmake-package = "spdlog"
target = "spdlog::spdlog"
dependencies = ["fmt"]
cmake-options = { SPDLOG_FMT_EXTERNAL = true, SPDLOG_BUILD_EXAMPLE = false }
```

The dependency list makes depbolt build fmt first. The CMake option tells spdlog to use that installation. Changes to fmt affect the build ID of spdlog. Adapter edges specify build order. They do not select versions. Cycles are rejected.

## Headers and interface targets

For plain headers, use `kind = "header-only"`, `cpp-standard = 20` and an `include-dir` such as `"include"`. If the library also exports compile definitions or other settings through CMake, use its interface target. For a dependency named `json`, use

```toml
[adapters.json]
kind = "cmake-interface"
cpp-standard = 20
cmake-package = "nlohmann_json"
target = "nlohmann_json::nlohmann_json"
cmake-options = { JSON_Diagnostics = true }
```

Both CMake variants execute package code. Review the sources before running `depbolt build --allow-package-builds`. The last package log for the default profile is in `.depbolt/build/debug/logs/<name>.log`. Check logs for sensitive information before sharing them.

---

[Handbook](../README.md) · [Contents](../SUMMARY.md) · [Next · Caching](caching.md)

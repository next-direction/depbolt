# External package adapters

In schema 1 the root `adapters` table supplies [build metadata](manifest.md#build-metadata) for Git or path packages without `depbolt.toml`. Keys are package names. Values describe `header-only`, `cmake-library` or `cmake-interface` packages.

```toml
[adapters.json]
kind = "header-only"
cpp-standard = 20
include-dir = "single_include"

[adapters.fmt]
kind = "cmake-library"
cpp-standard = 20
cmake-package = "fmt"
target = "fmt::fmt"

[adapters.fmt.cmake-options]
FMT_TEST = false
FMT_INSTALL = true
```

Dependencies select the sources separately. Adapters may cover direct or transitive leaves. Selected dependencies cannot supply adapters.

## CMake options

CMake metadata in manifests and adapters accepts an optional `cmake-options` table, empty by default. Keys match `[A-Za-z_][A-Za-z0-9_]*`. Reserve `CMAKE_` and `DEPBOLT_` prefixes and `BUILD_SHARED_LIBS` and `BUILD_TESTING`. Each TOML boolean becomes one `-DNAME:BOOL=ON` or `-DNAME:BOOL=OFF` argument for that package.

## Evaluation

1. Resolution treats packages without manifests as leaves. Adapter build edges leave source identity and lockfile unchanged.
2. Before CMake require exactly one adapter per package missing a manifest. Reject unknown adapters and adapters overlapping existing manifests. Validate existing manifests.
3. Apply normal include, export and package permission rules. CMake requires `--allow-package-builds`.
4. Adapter and option edits affect the next build. Source requirement or [linkage](linkage.md) changes need `update`. After `remove`, delete orphan adapters manually. Invalid mappings return 1 with a package diagnostic.

## Build edges and interface targets

- `cmake-interface` requires C++20, `cmake-package` and `target` and accepts boolean options. Install and require an imported `INTERFACE_LIBRARY`. CMake propagates usage requirements. No adapter `linkage`, shared requests or runtime copies apply. Interface packages and their consumers bypass the artifact cache because header installation provides no compiler evidence.
- Both CMake adapter kinds accept `dependencies`, a unique list of other active direct root dependencies, default `[]`. Add these edges after locked validation for build order, available Config packages and transitive IDs only. Reject unknowns, self-references, duplicates and cycles before the first package build.

Each executed build replaces profile `logs/<name>.log` with configure, build and installation output through the first failure. Hits retain previous logs. Script output can contain secrets. Project `.depbolt/build/comparisons/` stores cumulative checksums of input groups across profiles without environment values. On misses report the first group differing from the last successful build or hit if available.

## Verification

With Git, Cargo and both [compiler families](toolchain.md), `cargo test --locked --test build -- --include-ignored` checks external packages, options, lock stability and invalid adapters.

The [integration fixture](../../tests/fixtures/adapters/check.sh) downloads SHA-256-pinned GitHub archives and runs upstream build scripts for fmt 11.2.0, spdlog 1.15.3 using external fmt, nlohmann/json 3.12.0 with diagnostics, shared yaml-cpp 0.8.0 and Catch2 3.8.1 with a custom test entry point. Use Bash, curl, tar, sha256sum, dpkg, GCC 13+, CMake and Ninja without extra search paths.

```sh
export PATH="/usr/bin:$PATH"
cargo build --locked
bash tests/fixtures/adapters/check.sh
```

Alternatively set `ARCHIVES` to a directory with five `<tag>.tgz` files. The script prints and retains its temporary directory for diagnosis. Expect native CTest and two depbolt runs with identical locks and IDs. The second reuses four compiled packages and reconfigures and installs JSON. Ninja recompiles no C++ files.

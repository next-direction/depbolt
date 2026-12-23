# CMake libraries

## Package contract

Schema 1 supports static and shared libraries through a manifest or [adapter](package-adapters.md). Set `build.kind = "cmake-library"`, `build.cmake-package` to the installed Config package name and `build.target` to its exported target. Both names must be unique in the graph.

The root needs a regular `CMakeLists.txt` supporting out-of-source Ninja builds with the selected GCC or Clang, C++20 and the application [profile](profiles.md). depbolt sets `BUILD_SHARED_LIBS` according to [linkage](linkage.md), `BUILD_TESTING=OFF`, `CMAKE_CXX_SCAN_FOR_MODULES=OFF` and package-specific [boolean options](package-adapters.md#cmake-options).

Install the library, public headers and a Config file discoverable by `find_package(... CONFIG REQUIRED)` under `CMAKE_INSTALL_PREFIX`. The imported target must expose include and link requirements and have the selected type `STATIC_LIBRARY` or `SHARED_LIBRARY`.

## Build order

1. Validate manifests and required files. Require `--allow-package-builds` for this invocation before executing package code or using a [cached installation](artifact-cache.md). Report package and source. The graph selects [isolation](build.md#linux-isolation-for-zot).
2. Process dependencies first, choosing ready packages alphabetically. For each fresh build allocate separate temporary build and install directories.
3. Inject a generated file via `CMAKE_PROJECT_INCLUDE` before package targets. Make transitive header directories available and look up installed Config packages in their respective prefixes.
4. Run `cmake --build` and `cmake --install`. The package author defines target link relationships. Consumers must be able to load installed configurations.
5. The generated application loads configurations in topological order, validates targets and uses `target_link_libraries` in reverse order.

Stop on the first failure. Retain required runtime libraries before cleaning temporary builds, prefixes and source copies.

## Verification

With both [compiler families](toolchain.md), Git and Cargo run `cargo test --locked --test build -- --include-ignored`. Check transitive headers and libraries, local edits, missing permission and invalid exports.
